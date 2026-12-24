//! Opt-in Live-Verifikation von [`GeminiProvider`] gegen die echte Google-Gemini-API.
//!
//! Alle Tests in dieser Datei tragen `#[ignore]`, damit die reguläre Offline-CI
//! (`cargo test`) deterministisch und ohne Internetzugang oder API-Key läuft.
//! `cargo clippy -p aibui-core --all-targets -- -D warnings` prüft die Datei
//! dennoch stets mit.
//!
//! Ausführung (mit API-Key im GNOME Keyring oder in `GEMINI_API_KEY`):
//! ```bash
//! cargo test -p aibui-core --test gemini_live -- --ignored --nocapture
//! ```
//!
//! Optionale Umgebungsvariablen:
//! - `AIBUI_LIVE_MODEL` (Standard: `gemini-helium`)
//! - `AIBUI_LIVE_BATCH_TIMEOUT_SECS` (Standard: `1200`)
//! - `AIBUI_LIVE_BG_TIMEOUT_SECS` (Standard: `300`)

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aibui_core::{
    AutoNameConfig, BatchProvider, BatchStartRequest, DEFAULT_GEMINI_BASE_URL, ExecutionMode,
    FileCacheStore, GeminiHttpTransport, GeminiProvider, GeminiTransport, HttpClientConfig,
    JobStatus, JobStore, KeySource, NAME_MAX_CHARS, Provider, SecretStore, SharedJobStoreCache,
    SystemSecretStore, sha256_hex,
};
use jiff::Timestamp;
use uuid::Uuid;

const DEFAULT_LIVE_MODEL: &str = "gemini-helium";
const DEFAULT_BATCH_TIMEOUT_SECS: u64 = 1_200;
const DEFAULT_BG_TIMEOUT_SECS: u64 = 300;
const BG_CANCEL_POLL_TIMEOUT_SECS: u64 = 60;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

fn live_model() -> String {
    std::env::var("AIBUI_LIVE_MODEL")
        .ok()
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty())
        .unwrap_or_else(|| DEFAULT_LIVE_MODEL.to_string())
}

fn env_timeout_secs(var_name: &str, default_secs: u64) -> Duration {
    let secs = std::env::var(var_name)
        .ok()
        .and_then(|val| val.trim().parse::<u64>().ok())
        .filter(|val| *val > 0)
        .unwrap_or(default_secs);
    Duration::from_secs(secs)
}

fn load_live_api_key() -> (String, KeySource) {
    let store = SystemSecretStore;
    match store.get_api_key(Provider::Gemini) {
        Ok(Some((key, source))) => (key, source),
        Ok(None) => panic!(
            "Kein Gemini-API-Key gefunden. Bitte im Ubuntu-Schlüsselbund \
             (service=ai-batch-rusty-ui, username=gemini-api-key) hinterlegen \
             oder GEMINI_API_KEY setzen."
        ),
        Err(err) => panic!("Gemini-API-Key konnte nicht gelesen werden: {err}"),
    }
}

fn build_live_provider() -> (
    GeminiProvider,
    Arc<SharedJobStoreCache>,
    tempfile::TempDir,
    KeySource,
    String,
) {
    let (api_key, source) = load_live_api_key();
    let dir = tempfile::tempdir().expect("temporäres Datenverzeichnis anlegen");
    let store = Arc::new(Mutex::new(
        JobStore::open_in_memory().expect("In-Memory-SQLite öffnen"),
    ));
    let cache = Arc::new(SharedJobStoreCache::new(store));
    let provider = GeminiProvider::new(api_key.clone(), cache.clone(), dir.path())
        .expect("GeminiProvider initialisieren");
    (provider, cache, dir, source, api_key)
}

fn unique_nonce() -> String {
    let stamp = Timestamp::now().strftime("%Y%m%d-%H%M%S");
    let short: String = Uuid::new_v4()
        .simple()
        .to_string()
        .chars()
        .take(8)
        .collect();
    format!("{stamp}-{short}")
}

fn is_wrapped_in_quotes(text: &str) -> bool {
    let quote_pairs = [('"', '"'), ('\'', '\''), ('„', '“'), ('«', '»')];
    quote_pairs
        .iter()
        .any(|(open, close)| text.starts_with(*open) && text.ends_with(*close))
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen generativelanguage.googleapis.com (opt-in)"]
async fn live_auto_naming_gemini_3_5_flash_lite() {
    let (provider, _cache, _dir, source, _key) = build_live_provider();
    let cfg = AutoNameConfig::default();
    let prompts =
        vec!["Erkläre kurz den Unterschied zwischen TCP und UDP für Einsteiger.".to_string()];

    let started = Instant::now();
    let title = provider
        .generate_job_name(&prompts, &cfg)
        .await
        .expect("generate_job_name erfolgreich");
    let elapsed = started.elapsed();
    println!(
        "[live-auto-naming] source={source:?} model={} think={} elapsed={elapsed:.2?} title={title:?}",
        cfg.model, cfg.thinking_level
    );

    assert!(!title.is_empty(), "Auto-Naming lieferte leeren Titel");
    assert!(
        title.chars().count() <= NAME_MAX_CHARS + 1,
        "Titel zu lang: {title:?}"
    );
    assert!(
        !is_wrapped_in_quotes(&title),
        "Titel darf nicht in Anführungszeichen stehen: {title:?}"
    );
    assert!(
        !title.ends_with('.'),
        "Titel darf nicht mit Punkt enden: {title:?}"
    );

    let choice = provider
        .choose_job_label(
            "",
            Provider::Gemini,
            ExecutionMode::Batch,
            &prompts,
            true,
            &cfg,
        )
        .await;
    println!(
        "[live-auto-naming] choose_job_label generated={} warning={:?} label={:?}",
        choice.generated, choice.warning, choice.label
    );
    assert!(choice.generated, "Erwartet generated=true");
    assert!(
        choice.warning.is_none(),
        "Unerwartete Warnung: {:?}",
        choice.warning
    );
    assert!(!choice.label.is_empty(), "Label darf nicht leer sein");
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen generativelanguage.googleapis.com (opt-in)"]
async fn live_files_api_resumable_upload_active_and_cache_reuse() {
    let (provider, cache, _dir, source, api_key) = build_live_provider();
    let nonce = unique_nonce();
    let content =
        format!("AI Batch Rusty UI – Live-Probe für Files API.\nNonce: {nonce}\nUmlaute: äöüß €\n");
    let bytes = content.as_bytes();
    let expected_hash = sha256_hex(bytes);

    let started = Instant::now();
    let first = provider
        .upload_file("live-probe.txt", bytes, "")
        .await
        .expect("Erster resumable Upload erfolgreich");
    let first_elapsed = started.elapsed();
    println!(
        "[live-files] source={source:?} first_upload elapsed={first_elapsed:.2?} id={} mime={}",
        first.id, first.mime_type
    );
    assert!(
        first.id.contains("/files/") || first.id.starts_with("files/"),
        "Unerwartete File-ID: {}",
        first.id
    );
    assert_eq!(first.mime_type, "text/plain");
    assert_eq!(first.sha256, expected_hash);

    let cached = cache
        .get_cached_file(Provider::Gemini, &expected_hash)
        .expect("Cache lesen")
        .expect("Eintrag im SHA-256-Cache erwartet");
    assert_eq!(cached.remote_file_id, first.id);
    assert!(
        cached.expires_at.is_some(),
        "Ablaufzeitpunkt im Cache erwartet"
    );
    println!(
        "[live-files] cache_hit_ready expires_at={:?}",
        cached.expires_at
    );

    // Zweiter Upload mit identischem Inhalt unter anderem Dateinamen -> Cache-Wiederverwendung
    let started_second = Instant::now();
    let second = provider
        .upload_file("live-probe-kopie.txt", bytes, "")
        .await
        .expect("Zweiter Upload mit Cache-Wiederverwendung erfolgreich");
    let second_elapsed = started_second.elapsed();
    println!(
        "[live-files] second_upload elapsed={second_elapsed:.2?} id={} original_name={}",
        second.id, second.original_name
    );
    assert_eq!(second.id, first.id, "Cache-Wiederverwendung erwartet");
    assert_eq!(second.original_name, "live-probe-kopie.txt");
    assert_eq!(second.sha256, first.sha256);

    // Direkte Kontrolle des Remote-Dateistatus über GeminiHttpTransport
    let transport = GeminiHttpTransport::new(
        api_key,
        DEFAULT_GEMINI_BASE_URL,
        &HttpClientConfig::default(),
        &HttpClientConfig::quick(),
    )
    .expect("GeminiHttpTransport erstellen");
    let info = transport
        .get_file(&first.id)
        .await
        .expect("get_file erfolgreich");
    println!(
        "[live-files] get_file name={} state={:?} mime={:?} expiration={:?}",
        info.name, info.state, info.mime_type, info.expiration_time
    );
    assert!(info.is_active(), "Datei muss ACTIVE sein: {info:?}");
    assert_eq!(info.state.as_deref(), Some("ACTIVE"));
}

async fn poll_until_done(
    provider: &GeminiProvider,
    mut handle: aibui_core::BatchJobHandle,
    timeout: Duration,
    interval: Duration,
    tag: &str,
) -> aibui_core::BatchPollResult {
    let started = Instant::now();
    loop {
        let poll = provider
            .poll_batch(&handle)
            .await
            .unwrap_or_else(|err| panic!("[{tag}] Polling fehlgeschlagen: {err}"));
        println!(
            "[{tag}] elapsed={:.1?} status={:?} provider_state={} rows={} api_model={:?}",
            started.elapsed(),
            poll.status,
            poll.provider_state,
            poll.rows.as_ref().map_or(0, Vec::len),
            poll.api_model
        );
        if let Some(ref rows) = poll.rows {
            handle = handle.with_known_rows(rows.clone());
        }
        if !matches!(poll.status, JobStatus::Submitting | JobStatus::Running) {
            return poll;
        }
        assert!(
            started.elapsed() < timeout,
            "[{tag}] Timeout nach {timeout:?} beim Warten auf Job {}",
            handle.job_name
        );
        tokio::time::sleep(interval).await;
    }
}

async fn verify_background_completion(
    provider: &GeminiProvider,
    model: &str,
    source: KeySource,
    timeout: Duration,
) {
    let req = BatchStartRequest {
        label: format!("live-bg-{}", unique_nonce()),
        model: model.to_string(),
        mode: ExecutionMode::Background,
        system: "Antworte knapp und präzise auf Deutsch.".to_string(),
        files: Vec::new(),
        prompts: vec!["Antworte mit genau einem Satz auf Deutsch: Was ist 6 mal 7?".to_string()],
        thinking_effort: Some("minimal".to_string()),
        max_output_tokens: 1_024,
        enable_prompt_cache: false,
        enable_code_execution: false,
    };

    let handle = provider
        .start_batch(req)
        .await
        .expect("Hintergrund-Interaktion starten");
    println!(
        "[live-bg] source={source:?} model={model} started job={} interactions={:?}",
        handle.job_name, handle.interactions
    );

    let finished =
        poll_until_done(provider, handle, timeout, Duration::from_secs(3), "live-bg").await;
    assert_eq!(finished.status, JobStatus::Succeeded);
    assert_eq!(finished.provider_state, "completed");
    assert!(finished.api_model.is_some(), "api_model erwartet");

    let rows = finished.rows.expect("Ergebniszeilen erwartet");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    println!(
        "[live-bg] done finish={} api_model={:?} row_model={} usage=(in={}, cached={}, think={}, out={}, tool={}) text={:?}",
        row.finish,
        finished.api_model,
        row.model,
        row.usage.input,
        row.usage.cached,
        row.usage.thinking,
        row.usage.output,
        row.usage.tool,
        row.text
    );
    assert!(row.error.is_none(), "Zeilenfehler: {:?}", row.error);
    assert_eq!(row.finish, "STOP");
    assert!(
        row.text.contains("42"),
        "Erwartete Antwort mit '42', erhalten: {:?}",
        row.text
    );
    assert!(row.usage.input > 0, "input_tokens müssen > 0 sein");
    assert!(row.usage.output > 0, "output_tokens müssen > 0 sein");
}

async fn verify_background_cancel(provider: &GeminiProvider, model: &str) {
    let cancel_req = BatchStartRequest {
        label: format!("live-bg-cancel-{}", unique_nonce()),
        model: model.to_string(),
        mode: ExecutionMode::Background,
        system: String::new(),
        files: Vec::new(),
        prompts: vec![
            "Schreibe eine ausführliche Abhandlung mit mindestens 2500 Wörtern über die Geschichte der Kryptographie von der Antike bis zur Post-Quanten-Kryptographie.".to_string(),
        ],
        thinking_effort: Some("high".to_string()),
        max_output_tokens: 8_192,
        enable_prompt_cache: false,
        enable_code_execution: false,
    };
    let cancel_handle = provider
        .start_batch(cancel_req)
        .await
        .expect("Abzubrechende Hintergrund-Interaktion starten");
    println!(
        "[live-bg-cancel] started job={} interactions={:?}",
        cancel_handle.job_name, cancel_handle.interactions
    );
    provider
        .cancel_batch(&cancel_handle)
        .await
        .expect("cancel_batch für Hintergrund-Interaktion erfolgreich");
    println!("[live-bg-cancel] cancel_batch returned Ok(())");

    let cancelled = poll_until_done(
        provider,
        cancel_handle,
        Duration::from_secs(BG_CANCEL_POLL_TIMEOUT_SECS),
        Duration::from_secs(2),
        "live-bg-cancel",
    )
    .await;
    assert_eq!(cancelled.status, JobStatus::Cancelled);
    assert_eq!(cancelled.provider_state, "cancelled");
    let cancel_rows = cancelled.rows.expect("Zeilen nach Abbruch erwartet");
    assert_eq!(cancel_rows.len(), 1);
    assert_eq!(cancel_rows[0].finish, "CANCELLED");
}

fn verify_png_artifact(data_dir: &std::path::Path, row: &aibui_core::JobRow) {
    let png_file = row
        .files
        .iter()
        .find(|f| {
            f.error.is_none()
                && f.name.as_deref().is_some_and(|n| n.ends_with(".png"))
                && f.path
                    .as_deref()
                    .is_some_and(|p| p.starts_with("artifacts/"))
        })
        .expect("Erfolgreich gesichertes PNG unter artifacts/ erwartet");

    let rel_path = png_file.path.as_deref().expect("relativer Pfad vorhanden");
    let png_bytes = fs::read(data_dir.join(rel_path)).expect("PNG-Artefakt lesen");
    assert!(!png_bytes.is_empty(), "PNG-Datei darf nicht leer sein");
    assert!(
        png_bytes.starts_with(PNG_MAGIC),
        "Artefakt beginnt nicht mit PNG-Signatur"
    );
    println!(
        "[live-batch] artifact_verified path={rel_path} size={} bytes",
        png_bytes.len()
    );

    let serialized = serde_json::to_string(row).expect("JobRow serialisieren");
    assert!(
        !serialized.contains("iVBORw0KGgo"),
        "JobRow darf keine eingebetteten Base64-PNG-Daten enthalten"
    );
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen generativelanguage.googleapis.com (opt-in)"]
async fn live_background_interaction_status_parsing_and_cancel() {
    let (provider, _cache, _dir, source, _key) = build_live_provider();
    let model = live_model();
    let timeout = env_timeout_secs("AIBUI_LIVE_BG_TIMEOUT_SECS", DEFAULT_BG_TIMEOUT_SECS);
    verify_background_completion(&provider, &model, source, timeout).await;
    verify_background_cancel(&provider, &model).await;
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen generativelanguage.googleapis.com (opt-in)"]
async fn live_batch_code_execution_download_tool_tokens_and_png() {
    let (provider, _cache, dir, source, _key) = build_live_provider();
    let model = live_model();
    let timeout = env_timeout_secs("AIBUI_LIVE_BATCH_TIMEOUT_SECS", DEFAULT_BATCH_TIMEOUT_SECS);

    let req = BatchStartRequest {
        label: format!("live-batch-{}", unique_nonce()),
        model: model.clone(),
        mode: ExecutionMode::Batch,
        system: "Nutze die Code-Ausführung mit matplotlib für das gewünschte Diagramm.".to_string(),
        files: Vec::new(),
        prompts: vec![
            "Führe Python-Code mit matplotlib aus, zeichne ein einfaches Balkendiagramm für die Werte A=2, B=5, C=3, speichere es als PNG und zeige es mit plt.show(). Schreibe danach einen kurzen Satz auf Deutsch.".to_string(),
        ],
        thinking_effort: Some("low".to_string()),
        max_output_tokens: 4_096,
        enable_prompt_cache: false,
        enable_code_execution: true,
    };

    let handle = provider
        .start_batch(req)
        .await
        .expect("Batch-Job mit code_execution starten");
    println!(
        "[live-batch] source={source:?} model={model} started job={}",
        handle.job_name
    );

    let finished = poll_until_done(
        &provider,
        handle,
        timeout,
        Duration::from_secs(10),
        "live-batch",
    )
    .await;
    assert_eq!(
        finished.status,
        JobStatus::Succeeded,
        "Batch endete mit Fehler: {:?}",
        finished.error
    );
    assert_eq!(finished.provider_state, "JOB_STATE_SUCCEEDED");

    let rows = finished.rows.expect("Batch-Ergebniszeilen erwartet");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    println!(
        "[live-batch] done finish={} row_model={} usage=(in={}, cached={}, think={}, out={}, tool={}) files={} text={:?}",
        row.finish,
        row.model,
        row.usage.input,
        row.usage.cached,
        row.usage.thinking,
        row.usage.output,
        row.usage.tool,
        row.files.len(),
        row.text
    );
    assert!(row.error.is_none(), "Zeilenfehler: {:?}", row.error);
    assert!(row.usage.input > 0, "promptTokenCount muss > 0 sein");
    assert!(
        row.usage.tool > 0,
        "toolUsePromptTokenCount muss > 0 sein, raw={}",
        row.usage.raw
    );
    assert!(
        !row.files.is_empty(),
        "Mindestens ein PNG-Artefakt erwartet"
    );
    verify_png_artifact(dir.path(), row);
}
