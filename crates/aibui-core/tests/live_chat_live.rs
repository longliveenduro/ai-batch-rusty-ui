//! Opt-in Live-Verifikation der Live-Chat-SSE-Provider (Gemini, OpenAI, Claude)
//! gegen die echten Provider-APIs (inkl. Code-Ausführung, Artefakt-Speicherung,
//! Claude-1h-Prompt-Cache und Files-API-Fehlercodes).
//!
//! Alle Tests in dieser Datei tragen `#[ignore]`, damit die reguläre Offline-CI
//! (`cargo test --workspace`) deterministisch und ohne Internetzugang oder API-Keys läuft.
//! `cargo clippy --workspace --all-targets -- -D warnings` prüft die Datei dennoch mit.
//!
//! Ausführung (mit API-Keys im Ubuntu-Schlüsselbund oder als Env-Variablen):
//! ```bash
//! cargo test -p aibui-core --test live_chat_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Optionale Umgebungsvariablen:
//! - `AIBUI_LIVE_GEMINI_MODEL` (Fallback: `AIBUI_LIVE_MODEL`, Standard: `gemini-helium`)
//! - `AIBUI_LIVE_OPENAI_MODEL` (Standard: `gpt-6-luna`)
//! - `AIBUI_LIVE_CLAUDE_MODEL` (Standard: `claude-haiku-5-5`)
//! - `AIBUI_LIVE_STREAM_TIMEOUT_SECS` (Standard: `120`)

use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aibui_core::{
    ANTHROPIC_API_VERSION, ArtifactStore, CLAUDE_CODE_EXECUTION_TOOL_TYPE, ClaudeLiveChatProvider,
    DEFAULT_CLAUDE_BASE_URL, DefaultLiveChatProviderFactory, ExecutionMode, FileCacheStore,
    GeminiLiveChatProvider, HttpClientConfig, JobRow, JobStatus, JobStore, KeySource,
    LiveChatEvent, LiveChatEventSink, LiveChatMessage, LiveChatProvider, LiveChatRequest,
    LiveChatRole, LiveChatRunner, LiveChatStreamEvent, NoopEventSink, OpenAiLiveChatProvider,
    PriceBook, Provider, SecretStore, SendLiveChatRequest, SharedJobStoreCache, SystemSecretStore,
    UploadedFile, build_http_client, estimate_row_cost, mask_secrets, sha256_hex,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use serde_json::json;
use tokio::sync::{Notify, mpsc};
use uuid::Uuid;

const DEFAULT_GEMINI_MODEL: &str = "gemini-helium";
const DEFAULT_OPENAI_MODEL: &str = "gpt-6-luna";
const DEFAULT_CLAUDE_MODEL: &str = "claude-haiku-5-5";
const DEFAULT_STREAM_TIMEOUT_SECS: u64 = 120;
const CANCEL_WAIT_FOR_DELTA_SECS: u64 = 60;
const CANCEL_FINISH_TIMEOUT_SECS: u64 = 15;
const MIN_THINKING_DELTAS_BEFORE_CANCEL: usize = 3;
const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const NONEXISTENT_CLAUDE_FILE_ID: &str = "file_011111111111111111111111";

fn env_model(var_name: &str, fallback_var: Option<&str>, default: &str) -> String {
    let from_var = |name: &str| {
        std::env::var(name)
            .ok()
            .map(|val| val.trim().to_string())
            .filter(|val| !val.is_empty())
    };
    from_var(var_name)
        .or_else(|| fallback_var.and_then(from_var))
        .unwrap_or_else(|| default.to_string())
}

fn stream_timeout() -> Duration {
    let secs = std::env::var("AIBUI_LIVE_STREAM_TIMEOUT_SECS")
        .ok()
        .and_then(|val| val.trim().parse::<u64>().ok())
        .filter(|val| *val > 0)
        .unwrap_or(DEFAULT_STREAM_TIMEOUT_SECS);
    Duration::from_secs(secs)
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

fn short_code(prefix: &str) -> String {
    let short: String = Uuid::new_v4()
        .simple()
        .to_string()
        .chars()
        .take(8)
        .collect();
    format!("{prefix}-{short}")
}

fn load_api_key(provider: Provider) -> (String, KeySource) {
    let store = SystemSecretStore;
    match store.get_api_key(provider) {
        Ok(Some((key, source))) => {
            let masked = mask_secrets(&format!("token={key}"));
            assert!(
                !masked.contains(&key),
                "mask_secrets hat den echten {}-API-Key nicht maskiert",
                provider.display_name()
            );
            (key, source)
        }
        Ok(None) => panic!(
            "Kein {}-API-Key gefunden. Bitte im Ubuntu-Schlüsselbund \
             (service=ai-batch-rusty-ui, username={}) hinterlegen oder {} setzen.",
            provider.display_name(),
            provider.keyring_account(),
            provider.env_var_name()
        ),
        Err(err) => panic!(
            "{}-API-Key konnte nicht gelesen werden: {err}",
            provider.display_name()
        ),
    }
}

fn escape_pdf_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            c if c.is_ascii() => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

/// Erzeugt ein standardkonformes PDF 1.4 mit einer oder mehreren Textseiten.
fn build_multipage_pdf(pages: &[Vec<String>]) -> Vec<u8> {
    assert!(!pages.is_empty(), "PDF benötigt mindestens eine Seite");
    let font_obj_id = 3;
    let first_page_obj_id = 4;
    let mut page_ids = Vec::with_capacity(pages.len());
    let mut objects = Vec::with_capacity(3 + pages.len() * 2);

    // Platzhalter für Katalog, Pages und Font.
    objects.push(String::new());
    objects.push(String::new());
    objects.push(format!(
        "{font_obj_id} 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n"
    ));

    for (idx, lines) in pages.iter().enumerate() {
        let page_id = first_page_obj_id + idx * 2;
        let content_id = page_id + 1;
        page_ids.push(format!("{page_id} 0 R"));

        let mut stream = String::from("BT\n/F1 11 Tf\n54 740 Td\n14 TL\n");
        for (line_idx, line) in lines.iter().enumerate() {
            if line_idx > 0 {
                stream.push_str("T*\n");
            }
            let _ = writeln!(stream, "({}) Tj", escape_pdf_literal(line));
        }
        stream.push_str("ET\n");

        objects.push(format!(
            "{page_id} 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /Font << /F1 {font_obj_id} 0 R >> >> /Contents {content_id} 0 R >>\nendobj\n"
        ));
        objects.push(format!(
            "{content_id} 0 obj\n<< /Length {} >>\nstream\n{stream}endstream\nendobj\n",
            stream.len()
        ));
    }

    objects[0] = "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string();
    objects[1] = format!(
        "2 0 obj\n<< /Type /Pages /Kids [{}] /Count {} >>\nendobj\n",
        page_ids.join(" "),
        pages.len()
    );

    let mut pdf = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offsets = Vec::with_capacity(objects.len());
    for obj in &objects {
        offsets.push(pdf.len());
        pdf.extend_from_slice(obj.as_bytes());
    }

    let xref_offset = pdf.len();
    let _ = write!(pdf_buf_writer(&mut pdf), "xref\n0 {}\n", objects.len() + 1);
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for offset in offsets {
        let entry = format!("{offset:010} 00000 n \n");
        pdf.extend_from_slice(entry.as_bytes());
    }
    let trailer = format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
        objects.len() + 1
    );
    pdf.extend_from_slice(trailer.as_bytes());
    pdf
}

/// Erzeugt ein kleines, standardkonformes PDF 1.4 mit genau einer Textseite.
fn build_minimal_pdf(lines: &[String]) -> Vec<u8> {
    build_multipage_pdf(&[lines.to_vec()])
}

/// Erzeugt ein mehrseitiges Referenz-PDF für Prompt-Caching-Tests (sicher > 4.096 Tokens).
fn build_cache_probe_pdf(code_a: &str, code_b: &str, nonce: &str) -> Vec<u8> {
    let topics = [
        "Architektur",
        "Persistenz",
        "Streaming",
        "Sicherheit",
        "Artefakte",
        "Kostenschaetzung",
    ];
    let mut pages = Vec::with_capacity(topics.len());
    for (p_idx, topic) in topics.iter().enumerate() {
        let mut lines = vec![format!(
            "Technisches Referenzdokument Seite {} - Thema: {topic} - Lauf: {nonce}",
            p_idx + 1
        )];
        if p_idx == 0 {
            lines.push(format!("START-CODE: {code_a}"));
        }
        for i in 1..=36 {
            lines.push(format!(
                "Abschnitt {}.{:02} ({topic}): Komponenten tauschen typisierte Ereignisse \
                 ueber gepufferte Kanaele aus, validieren Eingaben deterministisch und \
                 protokollieren Latenzen ohne sensible Zugangsdaten im Klartext.",
                p_idx + 1,
                i
            ));
        }
        if p_idx + 1 == topics.len() {
            lines.push(format!("END-CODE: {code_b}"));
        }
        pages.push(lines);
    }
    build_multipage_pdf(&pages)
}

struct PdfBufWriter<'a>(&'a mut Vec<u8>);

impl std::fmt::Write for PdfBufWriter<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

fn pdf_buf_writer(buf: &mut Vec<u8>) -> PdfBufWriter<'_> {
    PdfBufWriter(buf)
}

fn build_test_store_and_cache() -> (
    Arc<Mutex<JobStore>>,
    Arc<SharedJobStoreCache>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().expect("temporäres Datenverzeichnis anlegen");
    let store = Arc::new(Mutex::new(
        JobStore::open_in_memory().expect("In-Memory-SQLite öffnen"),
    ));
    let cache = Arc::new(SharedJobStoreCache::new(Arc::clone(&store)));
    (store, cache, dir)
}

fn assert_no_secret_in_row(row: &JobRow, api_key: &str, provider: Provider) {
    let serialized = serde_json::to_string(row).expect("JobRow serialisieren");
    assert!(
        !serialized.contains(api_key),
        "JobRow für {} enthält den unmaskierten API-Key",
        provider.display_name()
    );
}

fn assert_no_base64_and_no_secret(
    row: &JobRow,
    api_key: &str,
    provider: Provider,
    artifact_bytes: Option<&[u8]>,
) {
    assert_no_secret_in_row(row, api_key, provider);
    let serialized = serde_json::to_string(row).expect("JobRow serialisieren");
    assert!(
        !serialized.contains("iVBORw0KGgo"),
        "JobRow für {} enthält Base64-PNG-Daten",
        provider.display_name()
    );
    if let Some(bytes) = artifact_bytes {
        let encoded = STANDARD.encode(bytes);
        if encoded.len() >= 32 {
            let probe = &encoded[encoded.len() / 3..encoded.len() / 3 + 32];
            assert!(
                !serialized.contains(probe),
                "JobRow für {} enthält Base64-Fragmente des Artefakts",
                provider.display_name()
            );
        }
    }
}

fn format_cost_usd(provider: Provider, model: &str, row: &JobRow) -> String {
    let book = PriceBook::built_in();
    let today = ZonedDateTime::now().date();
    match estimate_row_cost(
        &book,
        provider,
        model,
        ExecutionMode::LiveChat,
        today,
        &row.usage,
    ) {
        Some(usd) => format!("{:.6} USD", usd),
        None => "unbekannt".to_string(),
    }
}

fn verify_saved_png_artifact(
    data_dir: &Path,
    row: &JobRow,
    expected_scope_part: &str,
    tag: &str,
) -> (String, String, Vec<u8>) {
    let png_file = row
        .files
        .iter()
        .find(|f| {
            f.error.is_none()
                && f.name
                    .as_deref()
                    .is_some_and(|n| n.to_ascii_lowercase().ends_with(".png"))
                && f.path
                    .as_deref()
                    .is_some_and(|p| p.starts_with("artifacts/") && p.contains(expected_scope_part))
        })
        .unwrap_or_else(|| {
            panic!(
                "[{tag}] Erfolgreich gesichertes PNG unter artifacts/*{expected_scope_part}* erwartet, files={:?}",
                row.files
            )
        });

    let rel_path = png_file.path.as_deref().expect("relativer Pfad vorhanden");
    let png_bytes = fs::read(data_dir.join(rel_path)).expect("PNG-Artefakt lesen");
    assert!(!png_bytes.is_empty(), "[{tag}] PNG-Datei ist leer");
    assert!(
        png_bytes.starts_with(PNG_MAGIC),
        "[{tag}] Artefakt beginnt nicht mit PNG-Signatur"
    );
    assert_eq!(
        png_file.size,
        Some(png_bytes.len() as u64),
        "[{tag}] Abweichende Dateigröße in RowFile"
    );
    println!(
        "[{tag}] artifact_verified id={} name={:?} path={rel_path} size={} bytes",
        png_file.id,
        png_file.name,
        png_bytes.len()
    );
    (png_file.id.clone(), rel_path.to_string(), png_bytes)
}

#[derive(Default)]
struct CollectedStream {
    progress_steps: Vec<String>,
    thinking_deltas: usize,
    text_deltas: usize,
    thinking_text: String,
    text: String,
    container_updates: Vec<Option<String>>,
    completed: Option<JobRow>,
    failed: Option<String>,
}

async fn collect_stream_events(
    rx: &mut mpsc::UnboundedReceiver<LiveChatStreamEvent>,
    timeout: Duration,
) -> CollectedStream {
    let mut acc = CollectedStream::default();
    tokio::time::timeout(timeout, async {
        while let Some(ev) = rx.recv().await {
            match ev {
                LiveChatStreamEvent::Progress { step } => acc.progress_steps.push(step),
                LiveChatStreamEvent::ThinkingDelta { text } => {
                    acc.thinking_deltas += 1;
                    acc.thinking_text.push_str(&text);
                }
                LiveChatStreamEvent::TextDelta { text } => {
                    acc.text_deltas += 1;
                    acc.text.push_str(&text);
                }
                LiveChatStreamEvent::ContainerUpdated { container_id } => {
                    acc.container_updates.push(container_id);
                }
                LiveChatStreamEvent::Completed { row } => {
                    acc.completed = Some(*row);
                }
                LiveChatStreamEvent::Failed { message } => {
                    acc.failed = Some(message);
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Timeout nach {timeout:?} beim Einsammeln der SSE-Events"));
    acc
}

async fn verify_upload_and_cache(
    provider: &dyn LiveChatProvider,
    cache: &SharedJobStoreCache,
    expected_provider: Provider,
    prefix: &str,
    pdf_bytes: &[u8],
    tag: &str,
) -> UploadedFile {
    let expected_hash = sha256_hex(pdf_bytes);
    let name_a = format!("{prefix}-a.pdf");
    let started_first = Instant::now();
    let first = provider
        .upload_file(&name_a, pdf_bytes, "application/pdf")
        .await
        .unwrap_or_else(|err| panic!("[{tag}] Erster PDF-Upload fehlgeschlagen: {err}"));
    let first_elapsed = started_first.elapsed();
    println!(
        "[{tag}] upload_first elapsed={first_elapsed:.2?} id={} mime={} sha256={}",
        first.id, first.mime_type, first.sha256
    );
    assert!(!first.id.trim().is_empty(), "[{tag}] Leere Remote-File-ID");
    assert_eq!(first.mime_type, "application/pdf");
    assert_eq!(first.sha256, expected_hash);

    let cached = cache
        .get_cached_file(expected_provider, &expected_hash)
        .expect("Cache lesen")
        .expect("Cache-Eintrag nach Upload erwartet");
    assert_eq!(cached.remote_file_id, first.id);
    println!("[{tag}] cache_entry expires_at={:?}", cached.expires_at);

    let name_b = format!("{prefix}-b.pdf");
    let started_second = Instant::now();
    let second = provider
        .upload_file(&name_b, pdf_bytes, "application/pdf")
        .await
        .unwrap_or_else(|err| panic!("[{tag}] Zweiter PDF-Upload (Cache) fehlgeschlagen: {err}"));
    let second_elapsed = started_second.elapsed();
    println!(
        "[{tag}] upload_cached elapsed={second_elapsed:.2?} id={} name={}",
        second.id, second.original_name
    );
    assert_eq!(
        second.id, first.id,
        "[{tag}] Cache-Wiederverwendung erwartet"
    );
    assert_eq!(second.original_name, name_b);
    assert_eq!(second.sha256, first.sha256);
    first
}

async fn run_live_request(
    provider: &dyn LiveChatProvider,
    request: LiveChatRequest,
    tag: &str,
) -> (CollectedStream, Duration) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let started = Instant::now();
    let timeout = stream_timeout();
    let stream_fut = async {
        let res = provider.send_message_stream(request, tx).await;
        let collected = collect_stream_events(&mut rx, timeout).await;
        (res, collected)
    };
    let (res, collected) = tokio::time::timeout(timeout, stream_fut)
        .await
        .unwrap_or_else(|_| panic!("[{tag}] Stream-Timeout nach {timeout:?}"));
    let elapsed = started.elapsed();

    if let Err(ref err) = res {
        println!(
            "[{tag}] stream_err elapsed={elapsed:.2?} err={err} failed={:?}",
            collected.failed
        );
    }
    assert!(
        res.is_ok(),
        "[{tag}] send_message_stream fehlgeschlagen: {:?}",
        res.err()
    );
    assert!(
        collected.failed.is_none(),
        "[{tag}] Unerwartetes Failed-Event: {:?}",
        collected.failed
    );
    (collected, elapsed)
}

async fn run_stream_roundtrip(
    provider: &dyn LiveChatProvider,
    model: &str,
    uploaded: UploadedFile,
    effort: &str,
    max_output_tokens: u32,
    tag: &str,
) -> (CollectedStream, Duration) {
    let prompt = "Lies den Code aus dem angehängten PDF, berechne 17 * 23 Schritt für Schritt und nenne am Ende sowohl den exakten Code als auch das Ergebnis.";
    let request = LiveChatRequest {
        model: model.to_string(),
        system: "Antworte knapp und präzise auf Deutsch.".to_string(),
        files: vec![uploaded],
        messages: vec![LiveChatMessage {
            role: LiveChatRole::User,
            text: prompt.to_string(),
        }],
        thinking_effort: Some(effort.to_string()),
        max_output_tokens,
        enable_prompt_cache: false,
        enable_code_execution: false,
        artifact_entry: None,
        artifact_row_key: None,
        container_id: None,
    };
    run_live_request(provider, request, tag).await
}

struct RowCheck<'a> {
    expected_code: &'a str,
    api_key: &'a str,
    provider: Provider,
    source: KeySource,
    model: &'a str,
    elapsed: Duration,
    tag: &'a str,
}

fn log_and_assert_common_row(collected: &CollectedStream, check: &RowCheck<'_>) -> JobRow {
    let tag = check.tag;
    let row = collected
        .completed
        .clone()
        .unwrap_or_else(|| panic!("[{tag}] Kein Completed-Event empfangen"));
    println!(
        "[{tag}] source={:?} model={} api_model={} elapsed={:.2?} \
         thinking_deltas={} text_deltas={} thinking_len={} text_len={} finish={} \
         usage=(in={}, cached={}, think={}, out={}, tool={})",
        check.source,
        check.model,
        row.model,
        check.elapsed,
        collected.thinking_deltas,
        collected.text_deltas,
        row.thinking.as_deref().map_or(0, str::len),
        row.text.len(),
        row.finish,
        row.usage.input,
        row.usage.cached,
        row.usage.thinking,
        row.usage.output,
        row.usage.tool
    );
    println!("[{tag}] usage_raw={}", row.usage.raw);
    println!("[{tag}] text_preview={:?}", preview_chars(&row.text, 240));
    if let Some(ref thinking) = row.thinking {
        println!(
            "[{tag}] thinking_preview={:?}",
            preview_chars(thinking, 240)
        );
    }

    assert!(row.error.is_none(), "[{tag}] Zeilenfehler: {:?}", row.error);
    assert_eq!(row.finish, "STOP", "[{tag}] Unerwarteter finish-Grund");
    assert!(
        collected.text_deltas > 0,
        "[{tag}] Mindestens ein TextDelta erwartet"
    );
    assert!(
        row.text.contains(check.expected_code),
        "[{tag}] Antwort enthält den PDF-Code {:?} nicht: {:?}",
        check.expected_code,
        row.text
    );
    assert!(
        row.text.contains("391"),
        "[{tag}] Antwort enthält das Ergebnis 391 nicht: {:?}",
        row.text
    );
    assert!(
        row.usage.input > 0,
        "[{tag}] input-Tokens müssen > 0 sein, raw={}",
        row.usage.raw
    );
    assert!(
        row.usage.output > 0,
        "[{tag}] output-Tokens müssen > 0 sein, raw={}",
        row.usage.raw
    );
    assert!(
        row.usage.raw.is_object(),
        "[{tag}] usage.raw muss ein JSON-Objekt sein"
    );
    assert_no_secret_in_row(&row, check.api_key, check.provider);
    row
}

fn preview_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

struct CancelWatcherSink {
    ready_to_cancel: Arc<Notify>,
    triggered: AtomicBool,
    thinking_deltas: AtomicUsize,
    text_deltas: AtomicUsize,
    cancelled_row: Mutex<Option<JobRow>>,
    failed_message: Mutex<Option<String>>,
    api_key: String,
    leaked_secret: AtomicBool,
}

impl CancelWatcherSink {
    fn new(ready_to_cancel: Arc<Notify>, api_key: String) -> Self {
        Self {
            ready_to_cancel,
            triggered: AtomicBool::new(false),
            thinking_deltas: AtomicUsize::new(0),
            text_deltas: AtomicUsize::new(0),
            cancelled_row: Mutex::new(None),
            failed_message: Mutex::new(None),
            api_key,
            leaked_secret: AtomicBool::new(false),
        }
    }

    fn check_secret(&self, text: &str) {
        if !self.api_key.is_empty() && text.contains(&self.api_key) {
            self.leaked_secret.store(true, Ordering::SeqCst);
        }
    }

    fn trigger_once(&self) {
        if !self.triggered.swap(true, Ordering::SeqCst) {
            self.ready_to_cancel.notify_one();
        }
    }
}

impl LiveChatEventSink for CancelWatcherSink {
    fn emit(&self, event: LiveChatEvent) {
        match event {
            LiveChatEvent::ThinkingDelta { text, .. } => {
                self.check_secret(&text);
                let count = self.thinking_deltas.fetch_add(1, Ordering::SeqCst) + 1;
                if count >= MIN_THINKING_DELTAS_BEFORE_CANCEL {
                    self.trigger_once();
                }
            }
            LiveChatEvent::TextDelta { text, .. } => {
                self.check_secret(&text);
                self.text_deltas.fetch_add(1, Ordering::SeqCst);
                self.trigger_once();
            }
            LiveChatEvent::Cancelled { row, .. } => {
                if let Ok(json) = serde_json::to_string(&row) {
                    self.check_secret(&json);
                }
                *self.cancelled_row.lock().unwrap() = Some(*row);
            }
            LiveChatEvent::Failed { message, row, .. } => {
                self.check_secret(&message);
                if let Ok(json) = serde_json::to_string(&row) {
                    self.check_secret(&json);
                }
                *self.failed_message.lock().unwrap() = Some(message);
            }
            LiveChatEvent::Progress { step, .. } => self.check_secret(&step),
            LiveChatEvent::Completed { row, .. } => {
                if let Ok(json) = serde_json::to_string(&row) {
                    self.check_secret(&json);
                }
            }
        }
    }
}

async fn verify_runner_stream_cancel(provider: Provider, model: &str, effort: &str, tag: &str) {
    let (api_key, source) = load_api_key(provider);
    let (store, cache, dir) = build_test_store_and_cache();
    let factory = Arc::new(DefaultLiveChatProviderFactory::new(
        SystemSecretStore,
        cache,
        dir.path().to_path_buf(),
    ));
    let ready = Arc::new(Notify::new());
    let sink = Arc::new(CancelWatcherSink::new(Arc::clone(&ready), api_key.clone()));
    let runner = Arc::new(LiveChatRunner::new(
        Arc::clone(&store),
        factory,
        Arc::new(NoopEventSink),
        sink.clone(),
        ArtifactStore::new(dir.path()),
    ));

    let req = SendLiveChatRequest {
        session_id: None,
        provider,
        model: model.to_string(),
        label: format!("live-cancel-{}", unique_nonce()),
        system: "Schreibe ausführlich auf Deutsch.".to_string(),
        file_paths: Vec::new(),
        think: effort.to_string(),
        max_out: 4_096,
        cache: false,
        code: false,
        seed_turns: Vec::new(),
        prompt: "Schreibe eine ausführliche Abhandlung mit mindestens 2000 Wörtern über die Geschichte der Kryptographie von der Antike bis zur Post-Quanten-Kryptographie.".to_string(),
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    };

    let task = runner
        .start_turn(req)
        .await
        .unwrap_or_else(|err| panic!("[{tag}] start_turn fehlgeschlagen: {err}"));
    let session_id = task.session_id.clone();
    let started = Instant::now();
    let handle = tokio::spawn(Arc::clone(&runner).stream_turn(task));

    tokio::time::timeout(
        Duration::from_secs(CANCEL_WAIT_FOR_DELTA_SECS),
        ready.notified(),
    )
    .await
    .unwrap_or_else(|_| panic!("[{tag}] Timeout beim Warten auf erste Stream-Deltas"));

    let cancel_started = Instant::now();
    let cancelled = runner.cancel(&session_id);
    assert!(cancelled, "[{tag}] runner.cancel musste true liefern");

    tokio::time::timeout(Duration::from_secs(CANCEL_FINISH_TIMEOUT_SECS), handle)
        .await
        .unwrap_or_else(|_| panic!("[{tag}] Stream beendete sich nach Cancel nicht rechtzeitig"))
        .expect("Stream-Task sauber beendet");
    let cancel_elapsed = cancel_started.elapsed();

    println!(
        "[{tag}] source={source:?} model={model} effort={effort} total={:.2?} \
         cancel_to_stop={cancel_elapsed:.2?} thinking_deltas={} text_deltas={}",
        started.elapsed(),
        sink.thinking_deltas.load(Ordering::SeqCst),
        sink.text_deltas.load(Ordering::SeqCst)
    );

    assert!(
        !sink.leaked_secret.load(Ordering::SeqCst),
        "[{tag}] API-Key tauchte unmaskiert in LiveChatEvents auf"
    );
    assert!(
        sink.failed_message.lock().unwrap().is_none(),
        "[{tag}] Unerwartetes Failed-Event nach Abbruch: {:?}",
        sink.failed_message.lock().unwrap()
    );
    let cancelled_row = sink
        .cancelled_row
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| panic!("[{tag}] Kein Cancelled-Event empfangen"));
    assert_eq!(cancelled_row.finish, "CANCELLED");
    assert!(
        !cancelled_row.text.is_empty() || cancelled_row.thinking.is_some(),
        "[{tag}] Teil-text oder thinking nach Abbruch erwartet"
    );
    assert_no_secret_in_row(&cancelled_row, &api_key, provider);

    let entry = store
        .lock()
        .unwrap()
        .get_job(&session_id)
        .expect("SQLite lesen")
        .expect("Live-Chat-Sitzung in SQLite erwartet");
    assert_eq!(entry.status, JobStatus::Cancelled);
    assert_eq!(entry.provider_state.as_deref(), Some("cancelled"));
    assert_eq!(entry.rows.len(), 1);
    assert_eq!(entry.rows[0].finish, "CANCELLED");
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Gemini-API (opt-in)"]
async fn live_gemini_stream_thinking_usage_and_file_cache() {
    let (api_key, source) = load_api_key(Provider::Gemini);
    let (_store, cache, dir) = build_test_store_and_cache();
    let provider = GeminiLiveChatProvider::new(api_key.clone(), cache.clone(), dir.path())
        .expect("GeminiLiveChatProvider initialisieren");
    let model = env_model(
        "AIBUI_LIVE_GEMINI_MODEL",
        Some("AIBUI_LIVE_MODEL"),
        DEFAULT_GEMINI_MODEL,
    );
    let code = short_code("GEM-CODE");
    let pdf = build_minimal_pdf(&[
        "Probe-Dokument Gemini Live-Chat".to_string(),
        format!("Code: {code}"),
        format!("Nonce: {}", unique_nonce()),
    ]);

    let uploaded = verify_upload_and_cache(
        &provider,
        &cache,
        Provider::Gemini,
        "gemini-live-probe",
        &pdf,
        "live-chat-gemini",
    )
    .await;
    assert!(
        uploaded.id.contains("/files/") || uploaded.id.starts_with("files/"),
        "Unerwartete Gemini-File-ID: {}",
        uploaded.id
    );

    let (collected, elapsed) = run_stream_roundtrip(
        &provider,
        &model,
        uploaded,
        "medium",
        2_048,
        "live-chat-gemini",
    )
    .await;
    let row = log_and_assert_common_row(
        &collected,
        &RowCheck {
            expected_code: &code,
            api_key: &api_key,
            provider: Provider::Gemini,
            source,
            model: &model,
            elapsed,
            tag: "live-chat-gemini",
        },
    );
    assert!(
        collected.thinking_deltas > 0 && row.thinking.is_some(),
        "[live-chat-gemini] Thinking-Deltas & row.thinking erwartet (deltas={})",
        collected.thinking_deltas
    );
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Gemini-API (opt-in)"]
async fn live_gemini_stream_cancel() {
    let model = env_model(
        "AIBUI_LIVE_GEMINI_MODEL",
        Some("AIBUI_LIVE_MODEL"),
        DEFAULT_GEMINI_MODEL,
    );
    verify_runner_stream_cancel(Provider::Gemini, &model, "low", "live-chat-gemini-cancel").await;
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte OpenAI-API (opt-in)"]
async fn live_openai_stream_thinking_usage_and_file_cache() {
    let (api_key, source) = load_api_key(Provider::OpenAi);
    let (_store, cache, _dir) = build_test_store_and_cache();
    let provider =
        OpenAiLiveChatProvider::new(api_key.clone(), cache.clone()).expect("OpenAI init");
    let model = env_model("AIBUI_LIVE_OPENAI_MODEL", None, DEFAULT_OPENAI_MODEL);
    let code = short_code("OAI-CODE");
    let pdf = build_minimal_pdf(&[
        "Probe-Dokument OpenAI Live-Chat".to_string(),
        format!("Code: {code}"),
        format!("Nonce: {}", unique_nonce()),
    ]);

    let uploaded = verify_upload_and_cache(
        &provider,
        &cache,
        Provider::OpenAi,
        "openai-live-probe",
        &pdf,
        "live-chat-openai",
    )
    .await;
    assert!(
        uploaded.id.starts_with("file-"),
        "Unerwartete OpenAI-File-ID: {}",
        uploaded.id
    );
    let cached = cache
        .get_cached_file(Provider::OpenAi, &uploaded.sha256)
        .expect("Cache lesen")
        .expect("Cache-Eintrag vorhanden");
    assert!(
        cached.expires_at.is_some(),
        "Ablaufzeitpunkt im OpenAI-Cache erwartet"
    );

    let (collected, elapsed) = run_stream_roundtrip(
        &provider,
        &model,
        uploaded,
        "medium",
        2_048,
        "live-chat-openai",
    )
    .await;
    let row = log_and_assert_common_row(
        &collected,
        &RowCheck {
            expected_code: &code,
            api_key: &api_key,
            provider: Provider::OpenAi,
            source,
            model: &model,
            elapsed,
            tag: "live-chat-openai",
        },
    );

    let raw_out = row
        .usage
        .raw
        .get("output_tokens")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let raw_reasoning = row
        .usage
        .raw
        .get("output_tokens_details")
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    assert_eq!(row.usage.thinking, raw_reasoning);
    assert_eq!(row.usage.output, raw_out.saturating_sub(raw_reasoning));
    assert!(
        row.usage.thinking > 0,
        "[live-chat-openai] reasoning_tokens > 0 erwartet, raw={}",
        row.usage.raw
    );
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte OpenAI-API (opt-in)"]
async fn live_openai_stream_cancel() {
    let model = env_model("AIBUI_LIVE_OPENAI_MODEL", None, DEFAULT_OPENAI_MODEL);
    verify_runner_stream_cancel(Provider::OpenAi, &model, "low", "live-chat-openai-cancel").await;
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Claude-API (opt-in)"]
async fn live_claude_stream_thinking_usage_and_file_cache() {
    let (api_key, source) = load_api_key(Provider::Claude);
    let (_store, cache, dir) = build_test_store_and_cache();
    let provider = ClaudeLiveChatProvider::new(api_key.clone(), cache.clone(), dir.path())
        .expect("Claude init");
    let model = env_model("AIBUI_LIVE_CLAUDE_MODEL", None, DEFAULT_CLAUDE_MODEL);
    let code = short_code("CLD-CODE");
    let pdf = build_minimal_pdf(&[
        "Probe-Dokument Claude Live-Chat".to_string(),
        format!("Code: {code}"),
        format!("Nonce: {}", unique_nonce()),
    ]);

    let uploaded = verify_upload_and_cache(
        &provider,
        &cache,
        Provider::Claude,
        "claude-live-probe",
        &pdf,
        "live-chat-claude",
    )
    .await;
    assert!(
        uploaded.id.starts_with("file_"),
        "Unerwartete Claude-File-ID: {}",
        uploaded.id
    );
    let cached = cache
        .get_cached_file(Provider::Claude, &uploaded.sha256)
        .expect("Cache lesen")
        .expect("Cache-Eintrag vorhanden");
    let expires_at = cached
        .expires_at
        .expect("Server-expires_at im Claude-GA-Cache erwartet");
    assert_claude_ga_ttl_approx_72h(expires_at, "live-chat-claude");

    let (collected, elapsed) = run_stream_roundtrip(
        &provider,
        &model,
        uploaded,
        "medium",
        4_096,
        "live-chat-claude",
    )
    .await;
    let row = log_and_assert_common_row(
        &collected,
        &RowCheck {
            expected_code: &code,
            api_key: &api_key,
            provider: Provider::Claude,
            source,
            model: &model,
            elapsed,
            tag: "live-chat-claude",
        },
    );
    assert!(
        collected.thinking_deltas > 0 && row.thinking.is_some(),
        "[live-chat-claude] Adaptive-Thinking-Deltas & row.thinking erwartet (deltas={})",
        collected.thinking_deltas
    );
    assert!(
        row.usage.raw.get("cache_creation").is_some(),
        "[live-chat-claude] Roh-usage cache_creation erwartet, raw={}",
        row.usage.raw
    );
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Claude-API (opt-in)"]
async fn live_claude_stream_cancel() {
    let model = env_model("AIBUI_LIVE_CLAUDE_MODEL", None, DEFAULT_CLAUDE_MODEL);
    verify_runner_stream_cancel(Provider::Claude, &model, "low", "live-chat-claude-cancel").await;
}

fn log_row_summary(
    tag: &str,
    provider: Provider,
    source: KeySource,
    model: &str,
    collected: &CollectedStream,
    row: &JobRow,
    elapsed: Duration,
) {
    println!(
        "[{tag}] source={source:?} model={model} api_model={} elapsed={elapsed:.2?} \
         thinking_deltas={} text_deltas={} progress_steps={} finish={} \
         usage=(in={}, cached={}, think={}, out={}, tool={}) cost={}",
        row.model,
        collected.thinking_deltas,
        collected.text_deltas,
        collected.progress_steps.len(),
        row.finish,
        row.usage.input,
        row.usage.cached,
        row.usage.thinking,
        row.usage.output,
        row.usage.tool,
        format_cost_usd(provider, &row.model, row)
    );
    println!("[{tag}] usage_raw={}", row.usage.raw);
    println!("[{tag}] files={:?}", row.files);
    println!("[{tag}] text_escaped={:?}", preview_chars(&row.text, 400));
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Gemini-API (opt-in)"]
async fn live_gemini_code_execution_png_artifact_and_tool_tokens() {
    let tag = "live-chat-gemini-code";
    let (api_key, source) = load_api_key(Provider::Gemini);
    let (_store, cache, dir) = build_test_store_and_cache();
    let provider = GeminiLiveChatProvider::new(api_key.clone(), cache, dir.path())
        .expect("GeminiLiveChatProvider initialisieren");
    let model = env_model(
        "AIBUI_LIVE_GEMINI_MODEL",
        Some("AIBUI_LIVE_MODEL"),
        DEFAULT_GEMINI_MODEL,
    );
    let entry = format!("live/gem-code-{}", unique_nonce());
    let request = LiveChatRequest {
        model: model.clone(),
        system: "Nutze die Code-Ausführung mit matplotlib für das gewünschte Diagramm. Antworte knapp auf Deutsch.".to_string(),
        files: Vec::new(),
        messages: vec![LiveChatMessage {
            role: LiveChatRole::User,
            text: "Schreibe zuerst genau einen kurzen Einleitungssatz auf Deutsch. Führe danach Python-Code mit matplotlib aus, zeichne ein einfaches Balkendiagramm für die Werte A=2, B=5, C=3, speichere es als PNG und zeige es mit plt.show(). Schreibe nach der Code-Ausführung noch genau einen kurzen Abschlusssatz auf Deutsch.".to_string(),
        }],
        thinking_effort: Some("low".to_string()),
        max_output_tokens: 4_096,
        enable_prompt_cache: false,
        enable_code_execution: true,
        artifact_entry: Some(entry),
        artifact_row_key: Some("prompt-1".to_string()),
        container_id: None,
    };

    let (collected, elapsed) = run_live_request(&provider, request, tag).await;
    let row = collected
        .completed
        .clone()
        .unwrap_or_else(|| panic!("[{tag}] Kein Completed-Event empfangen"));
    log_row_summary(
        tag,
        Provider::Gemini,
        source,
        &model,
        &collected,
        &row,
        elapsed,
    );

    assert!(row.error.is_none(), "[{tag}] Zeilenfehler: {:?}", row.error);
    assert_eq!(row.finish, "STOP", "[{tag}] Unerwarteter finish-Grund");
    assert!(row.usage.input > 0, "[{tag}] usage.input > 0 erwartet");
    assert!(
        row.usage.tool > 0,
        "[{tag}] usage.tool > 0 erwartet, raw={}",
        row.usage.raw
    );
    assert!(
        row.text.contains("\n\n"),
        "[{tag}] Erwartet \\n\\n-Texttrennung um Code-/Bild-Blöcke, text={:?}",
        row.text
    );

    let (_file_id, _path, png_bytes) = verify_saved_png_artifact(dir.path(), &row, "prompt-1", tag);
    assert_no_base64_and_no_secret(&row, &api_key, Provider::Gemini, Some(&png_bytes));
}

fn claude_cache_request(
    model: &str,
    uploaded: UploadedFile,
    messages: Vec<LiveChatMessage>,
) -> LiveChatRequest {
    LiveChatRequest {
        model: model.to_string(),
        system: "Antworte knapp auf Deutsch.".to_string(),
        files: vec![uploaded],
        messages,
        thinking_effort: Some("low".to_string()),
        max_output_tokens: 1_024,
        enable_prompt_cache: true,
        enable_code_execution: false,
        artifact_entry: None,
        artifact_row_key: None,
        container_id: None,
    }
}

fn assert_claude_cache_turn_ok(row: &JobRow, expected_code: &str, api_key: &str, tag: &str) {
    assert!(row.error.is_none(), "[{tag}] Fehler: {:?}", row.error);
    assert_eq!(row.finish, "STOP", "[{tag}] Unerwarteter finish-Grund");
    assert!(
        row.text.contains(expected_code),
        "[{tag}] Antwort fehlt {expected_code}: {:?}",
        row.text
    );
    assert_no_secret_in_row(row, api_key, Provider::Claude);
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Claude-API (opt-in)"]
async fn live_claude_prompt_cache_1h_write_and_read() {
    let tag = "live-chat-claude-cache";
    let (api_key, source) = load_api_key(Provider::Claude);
    let (_store, cache, dir) = build_test_store_and_cache();
    let provider = ClaudeLiveChatProvider::new(api_key.clone(), cache, dir.path())
        .expect("ClaudeLiveChatProvider initialisieren");
    let model = env_model("AIBUI_LIVE_CLAUDE_MODEL", None, DEFAULT_CLAUDE_MODEL);
    let code_a = short_code("CLD-C1");
    let code_b = short_code("CLD-C2");
    let pdf = build_cache_probe_pdf(&code_a, &code_b, &unique_nonce());
    let uploaded = provider
        .upload_file("claude-cache-probe.pdf", &pdf, "application/pdf")
        .await
        .unwrap_or_else(|err| panic!("[{tag}] PDF-Upload fehlgeschlagen: {err}"));
    println!(
        "[{tag}] uploaded pdf bytes={} id={}",
        pdf.len(),
        uploaded.id
    );

    let prompt_1 = "Nenne nur den exakten START-CODE von Seite 1 des angehängten PDFs.";
    let req_1 = claude_cache_request(
        &model,
        uploaded.clone(),
        vec![LiveChatMessage {
            role: LiveChatRole::User,
            text: prompt_1.to_string(),
        }],
    );
    let (col_1, elapsed_1) = run_live_request(&provider, req_1, "live-chat-claude-cache-r1").await;
    let row_1 = col_1.completed.clone().expect("Runde 1 Completed");
    log_row_summary(
        "live-chat-claude-cache-r1",
        Provider::Claude,
        source,
        &model,
        &col_1,
        &row_1,
        elapsed_1,
    );
    assert_claude_cache_turn_ok(&row_1, &code_a, &api_key, "live-chat-claude-cache-r1");
    let write_1h = row_1
        .usage
        .raw
        .get("cache_creation")
        .and_then(|c| c.get("ephemeral_1h_input_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    assert!(
        write_1h > 0,
        "[{tag}] R1 ephemeral_1h_input_tokens > 0 erwartet, raw={}",
        row_1.usage.raw
    );
    assert!(
        row_1.usage.input >= write_1h,
        "[{tag}] R1 usage.input ({}) < write_1h ({write_1h})",
        row_1.usage.input
    );

    let req_2 = claude_cache_request(
        &model,
        uploaded,
        vec![
            LiveChatMessage {
                role: LiveChatRole::User,
                text: prompt_1.to_string(),
            },
            LiveChatMessage {
                role: LiveChatRole::Assistant,
                text: row_1.text.clone(),
            },
            LiveChatMessage {
                role: LiveChatRole::User,
                text: "Nenne nur den exakten END-CODE von der letzten Seite des PDFs.".to_string(),
            },
        ],
    );
    let (col_2, elapsed_2) = run_live_request(&provider, req_2, "live-chat-claude-cache-r2").await;
    let row_2 = col_2.completed.clone().expect("Runde 2 Completed");
    log_row_summary(
        "live-chat-claude-cache-r2",
        Provider::Claude,
        source,
        &model,
        &col_2,
        &row_2,
        elapsed_2,
    );
    assert_claude_cache_turn_ok(&row_2, &code_b, &api_key, "live-chat-claude-cache-r2");
    let raw_read = row_2
        .usage
        .raw
        .get("cache_read_input_tokens")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    assert!(
        raw_read > 0,
        "[{tag}] R2 cache_read_input_tokens > 0 erwartet, raw={}",
        row_2.usage.raw
    );
    assert_eq!(row_2.usage.cached, raw_read);
}

fn assert_claude_ga_ttl_approx_72h(expires_at: Timestamp, tag: &str) {
    let remaining = expires_at.duration_since(Timestamp::now());
    assert!(
        remaining >= SignedDuration::from_hours(71) && remaining <= SignedDuration::from_hours(73),
        "[{tag}] Erwartet expires_at ~72 h in der Zukunft, tatsächlich: {expires_at} ({remaining:?})"
    );
}

async fn claude_files_probe_get(
    client: &reqwest::Client,
    api_key: &str,
    path: &str,
) -> (u16, String) {
    let url = format!("{DEFAULT_CLAUDE_BASE_URL}{path}");
    let resp = client
        .get(&url)
        .header("x-api-key", api_key)
        .header("anthropic-version", ANTHROPIC_API_VERSION)
        .send()
        .await
        .unwrap_or_else(|err| {
            panic!(
                "GET {path} fehlgeschlagen: {}",
                mask_secrets(&err.to_string())
            )
        });
    let status = resp.status().as_u16();
    let body = mask_secrets(&resp.text().await.unwrap_or_default());
    assert!(
        !body.contains(api_key),
        "Antwort auf {path} enthielt unmaskierten API-Key"
    );
    (status, body)
}

async fn verify_claude_generated_file_meta(
    client: &reqwest::Client,
    api_key: &str,
    generated_file_id: &str,
    expected_png_bytes: usize,
    tag: &str,
) {
    let (status, body) =
        claude_files_probe_get(client, api_key, &format!("/v1/files/{generated_file_id}")).await;
    println!("[{tag}] probe generated_meta status={status} body={body}");
    assert_eq!(status, 200, "[{tag}] Metadaten der erzeugten Datei");
    let json: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        json.get("id").and_then(serde_json::Value::as_str),
        Some(generated_file_id)
    );
    assert!(
        json.get("filename")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    );
    assert!(json.get("expires_at").is_some());
    assert_eq!(
        json.get("downloadable")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        json.get("size_bytes").and_then(serde_json::Value::as_u64),
        Some(expected_png_bytes as u64)
    );
}

async fn verify_claude_uploaded_file_meta(
    client: &reqwest::Client,
    api_key: &str,
    file_id: &str,
    expected_bytes: usize,
    tag: &str,
) {
    let (status, body) =
        claude_files_probe_get(client, api_key, &format!("/v1/files/{file_id}")).await;
    println!("[{tag}] probe uploaded_meta status={status} body={body}");
    assert_eq!(status, 200, "[{tag}] Metadaten der hochgeladenen Datei");
    let json: serde_json::Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(
        json.get("id").and_then(serde_json::Value::as_str),
        Some(file_id)
    );
    assert_eq!(
        json.get("filename").and_then(serde_json::Value::as_str),
        Some("nicht-downloadbar.txt")
    );
    let expires_at = json
        .get("expires_at")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| s.parse::<Timestamp>().ok())
        .unwrap_or_else(|| panic!("[{tag}] RFC-3339 expires_at erwartet: {body}"));
    assert_claude_ga_ttl_approx_72h(expires_at, tag);
    assert_eq!(
        json.get("downloadable")
            .and_then(serde_json::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        json.get("size_bytes").and_then(serde_json::Value::as_u64),
        Some(expected_bytes as u64)
    );
}

async fn verify_claude_file_error_probes(
    client: &reqwest::Client,
    api_key: &str,
    uploaded_id: &str,
    tag: &str,
) {
    let (not_dl_status, not_dl_body) =
        claude_files_probe_get(client, api_key, &format!("/v1/files/{uploaded_id}/content")).await;
    println!("[{tag}] probe not_downloadable_content status={not_dl_status} body={not_dl_body}");
    assert_eq!(not_dl_status, 400, "[{tag}] Erwartet HTTP 400");
    let not_dl_json: serde_json::Value = serde_json::from_str(&not_dl_body).expect("JSON");
    assert_eq!(
        not_dl_json
            .pointer("/error/type")
            .and_then(serde_json::Value::as_str),
        Some("invalid_request_error")
    );
    assert_eq!(
        not_dl_json
            .pointer("/error/details/error_code")
            .and_then(serde_json::Value::as_str),
        Some("file_not_downloadable")
    );

    let (missing_status, missing_body) = claude_files_probe_get(
        client,
        api_key,
        &format!("/v1/files/{NONEXISTENT_CLAUDE_FILE_ID}/content"),
    )
    .await;
    println!("[{tag}] probe missing_content status={missing_status} body={missing_body}");
    assert_eq!(missing_status, 404, "[{tag}] Erwartet HTTP 404");
    let missing_json: serde_json::Value = serde_json::from_str(&missing_body).expect("JSON");
    assert_eq!(
        missing_json
            .pointer("/error/type")
            .and_then(serde_json::Value::as_str),
        Some("not_found_error")
    );
}

async fn verify_claude_files_api_error_codes(
    provider: &ClaudeLiveChatProvider,
    api_key: &str,
    generated_file_id: &str,
    expected_png_bytes: usize,
    tag: &str,
) {
    let client = build_http_client(&HttpClientConfig::quick()).expect("HTTP-Client");
    verify_claude_generated_file_meta(&client, api_key, generated_file_id, expected_png_bytes, tag)
        .await;
    let upload_bytes = format!("Probe {}", unique_nonce()).into_bytes();
    let uploaded = provider
        .upload_file("nicht-downloadbar.txt", &upload_bytes, "text/plain")
        .await
        .unwrap_or_else(|err| panic!("[{tag}] Test-Upload fehlgeschlagen: {err}"));
    verify_claude_uploaded_file_meta(&client, api_key, &uploaded.id, upload_bytes.len(), tag).await;
    verify_claude_file_error_probes(&client, api_key, &uploaded.id, tag).await;
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Claude-API (opt-in)"]
async fn live_claude_code_execution_artifact_download_and_error_codes() {
    let tag = "live-chat-claude-code";
    println!("[{tag}] tool_type={CLAUDE_CODE_EXECUTION_TOOL_TYPE}");
    let (api_key, source) = load_api_key(Provider::Claude);
    let (_store, cache, dir) = build_test_store_and_cache();
    let provider = ClaudeLiveChatProvider::new(api_key.clone(), cache, dir.path())
        .expect("ClaudeLiveChatProvider initialisieren");
    let model = env_model("AIBUI_LIVE_CLAUDE_MODEL", None, DEFAULT_CLAUDE_MODEL);
    let entry = format!("live/claude-code-{}", unique_nonce());
    let request = LiveChatRequest {
        model: model.clone(),
        system: "Nutze das Code-Ausführungswerkzeug, um die angeforderte PNG-Datei im Ausgabeverzeichnis ($OUTPUT_DIR) zu erzeugen. Antworte danach knapp auf Deutsch.".to_string(),
        files: Vec::new(),
        messages: vec![LiveChatMessage {
            role: LiveChatRole::User,
            text: "Schreibe zuerst einen kurzen Einleitungssatz auf Deutsch. Erzeuge anschließend mit Python (matplotlib oder Pillow) eine kleine PNG-Grafik namens chart.png (z. B. ein Balkendiagramm A=2, B=5, C=3) und speichere sie direkt auf oberster Ebene in $OUTPUT_DIR, damit sie zum Download bereitsteht. Schreibe danach einen kurzen Abschlusssatz auf Deutsch.".to_string(),
        }],
        thinking_effort: Some("low".to_string()),
        max_output_tokens: 4_096,
        enable_prompt_cache: false,
        enable_code_execution: true,
        artifact_entry: Some(entry.clone()),
        artifact_row_key: Some("prompt-1".to_string()),
        container_id: None,
    };

    let (collected, elapsed) = run_live_request(&provider, request, tag).await;
    let row = collected
        .completed
        .clone()
        .unwrap_or_else(|| panic!("[{tag}] Kein Completed-Event empfangen"));
    log_row_summary(
        tag,
        Provider::Claude,
        source,
        &model,
        &collected,
        &row,
        elapsed,
    );
    println!("[{tag}] progress_steps={:?}", collected.progress_steps);

    assert!(row.error.is_none(), "[{tag}] Zeilenfehler: {:?}", row.error);
    assert_eq!(row.finish, "STOP", "[{tag}] Unerwarteter finish-Grund");
    assert!(
        !collected.progress_steps.is_empty(),
        "[{tag}] Mindestens ein Progress-Event für den Datei-Download erwartet"
    );
    for step in &collected.progress_steps {
        assert!(!step.contains(&api_key), "[{tag}] Secret in Progress-Event");
    }

    let (file_id, _path, png_bytes) = verify_saved_png_artifact(dir.path(), &row, "prompt-1", tag);
    assert!(
        file_id.starts_with("file_"),
        "[{tag}] Unerwartete Claude-File-ID: {file_id}"
    );
    assert!(
        provider
            .artifacts()
            .saved_artifact(&entry, "prompt-1", &file_id)
            .is_some(),
        "[{tag}] Lokaler Artefakt-Cache-Hit erwartet"
    );
    assert_no_base64_and_no_secret(&row, &api_key, Provider::Claude, Some(&png_bytes));

    verify_claude_files_api_error_codes(&provider, &api_key, &file_id, png_bytes.len(), tag).await;
}

async fn probe_invalid_claude_container(api_key: &str, model: &str, invalid_id: &str, tag: &str) {
    let client = build_http_client(&HttpClientConfig::quick()).expect("HTTP-Client");
    let url = format!("{DEFAULT_CLAUDE_BASE_URL}/v1/messages");
    let body = json!({
        "model": model,
        "max_tokens": 256,
        "container": invalid_id,
        "tools": [{ "type": CLAUDE_CODE_EXECUTION_TOOL_TYPE, "name": "code_execution" }],
        "messages": [{
            "role": "user",
            "content": "Führe mit bash_code_execution genau den Befehl 'echo CONTAINER_OK' aus und antworte nur mit der Ausgabe."
        }]
    });
    let resp = client
        .post(&url)
        .header("x-api-key", api_key)
        .header("anthropic-version", ANTHROPIC_API_VERSION)
        .json(&body)
        .send()
        .await
        .unwrap_or_else(|err| {
            panic!(
                "[{tag}] Container-Probe fehlgeschlagen: {}",
                mask_secrets(&err.to_string())
            )
        });
    let status = resp.status().as_u16();
    let resp_body = mask_secrets(&resp.text().await.unwrap_or_default());
    assert!(
        !resp_body.contains(api_key),
        "[{tag}] Secret in Probe-Antwort"
    );
    println!("[{tag}] probe invalid_container status={status} body={resp_body}");
}

fn claude_container_req(
    model: &str,
    entry: &str,
    row_key: &str,
    text: &str,
    container_id: Option<String>,
) -> LiveChatRequest {
    LiveChatRequest {
        model: model.to_string(),
        system: "Antworte sehr knapp auf Deutsch.".to_string(),
        files: Vec::new(),
        messages: vec![LiveChatMessage {
            role: LiveChatRole::User,
            text: text.to_string(),
        }],
        thinking_effort: Some("low".to_string()),
        max_output_tokens: 1_024,
        enable_prompt_cache: false,
        enable_code_execution: true,
        artifact_entry: Some(entry.to_string()),
        artifact_row_key: Some(row_key.to_string()),
        container_id,
    }
}

fn assert_rescued_marker_file(data_dir: &Path, row: &JobRow, marker: &str, tag: &str) {
    assert!(!row.files.is_empty(), "[{tag}] Gerettete Datei erwartet");
    let rescued = row
        .files
        .iter()
        .find(|f| f.error.is_none() && f.path.is_some())
        .unwrap_or_else(|| {
            panic!(
                "[{tag}] Keine erfolgreich gespeicherte Datei: {:?}",
                row.files
            )
        });
    let full_path = ArtifactStore::new(data_dir)
        .resolve_artifact_file(rescued)
        .expect("Lokaler Artefaktpfad");
    let content = fs::read_to_string(&full_path).expect("Gerettete Datei lesen");
    println!(
        "[{tag}] rescued name={:?} content={:?}",
        rescued.name,
        content.trim()
    );
    assert!(
        content.contains(marker),
        "[{tag}] Erwartet {marker} in geretteter Datei, erhalten: {content:?}"
    );
}

async fn verify_invalid_container_auto_reset(
    provider: &ClaudeLiveChatProvider,
    api_key: &str,
    source: KeySource,
    model: &str,
    entry: &str,
    tag: &str,
) {
    let invalid_id = "container_011111111111111111111111";
    probe_invalid_claude_container(api_key, model, invalid_id, tag).await;
    let prompt_3 = "Führe mit bash_code_execution genau den Befehl 'echo CONTAINER_OK' aus und antworte nur mit der Ausgabe.";
    let (col_3, elapsed_3) = run_live_request(
        provider,
        claude_container_req(
            model,
            entry,
            "prompt-3",
            prompt_3,
            Some(invalid_id.to_string()),
        ),
        "live-chat-claude-cntr-reset",
    )
    .await;
    let row_3 = col_3.completed.clone().expect("R3 Completed");
    log_row_summary(
        "live-chat-claude-cntr-reset",
        Provider::Claude,
        source,
        model,
        &col_3,
        &row_3,
        elapsed_3,
    );
    println!(
        "[{tag}] r3 progress={:?} container_updates={:?}",
        col_3.progress_steps, col_3.container_updates
    );
    assert!(
        row_3.error.is_none(),
        "[{tag}] R3 Fehler: {:?}",
        row_3.error
    );
    assert!(
        col_3.container_updates.contains(&None),
        "[{tag}] Erwartet ContainerUpdated(None)"
    );
    assert!(
        row_3.text.contains("CONTAINER_OK"),
        "[{tag}] Erwartet CONTAINER_OK, text={:?}",
        row_3.text
    );
    let fresh_container = col_3.container_updates.iter().rev().find_map(Clone::clone);
    assert!(
        fresh_container
            .as_deref()
            .is_some_and(|id| id != invalid_id && id.starts_with("container_")),
        "[{tag}] Erwartet neue container_id, erhalten: {:?}",
        col_3.container_updates
    );
    assert_no_secret_in_row(&row_3, api_key, Provider::Claude);
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen echte Claude-API (opt-in)"]
async fn live_claude_container_reuse_rescue_and_invalid_container_reset() {
    let tag = "live-chat-claude-container";
    let (api_key, source) = load_api_key(Provider::Claude);
    let (_store, cache, dir) = build_test_store_and_cache();
    let provider = ClaudeLiveChatProvider::new(api_key.clone(), cache, dir.path())
        .expect("ClaudeLiveChatProvider initialisieren");
    let model = env_model("AIBUI_LIVE_CLAUDE_MODEL", None, DEFAULT_CLAUDE_MODEL);
    let entry = format!("live/claude-cntr-{}", unique_nonce());
    let marker = format!("RESCUE-{}", unique_nonce());

    // Runde 1: Datei absichtlich außerhalb von $OUTPUT_DIR anlegen und mit cat prüfen
    let prompt_1 = format!(
        "Führe mit bash_code_execution genau diesen Befehl aus: printf '%s' '{marker}' > /tmp/rescue_probe.txt && cat /tmp/rescue_probe.txt (NICHT in $OUTPUT_DIR schreiben). Bestätige kurz auf Deutsch."
    );
    let (col_1, elapsed_1) = run_live_request(
        &provider,
        claude_container_req(&model, &entry, "prompt-1", &prompt_1, None),
        "live-chat-claude-cntr-r1",
    )
    .await;
    let row_1 = col_1.completed.clone().expect("R1 Completed");
    log_row_summary(
        "live-chat-claude-cntr-r1",
        Provider::Claude,
        source,
        &model,
        &col_1,
        &row_1,
        elapsed_1,
    );
    println!("[{tag}] r1 container_updates={:?}", col_1.container_updates);
    let container_id = col_1
        .container_updates
        .iter()
        .rev()
        .find_map(Clone::clone)
        .unwrap_or_else(|| panic!("[{tag}] Kein container.id in Runde 1 empfangen"));
    assert!(
        row_1.error.is_none(),
        "[{tag}] R1 Fehler: {:?}",
        row_1.error
    );
    assert_no_secret_in_row(&row_1, &api_key, Provider::Claude);

    // Runde 2: OHNE den Marker im Prompt/Verlauf -> beweist echte Dateisystem-Persistenz im Container
    let prompt_2 = "Kopiere die bereits vorhandene Datei /tmp/rescue_probe.txt mit bash_code_execution direkt nach $OUTPUT_DIR/rescue_probe.txt (erstelle keinen neuen Text, sondern kopiere die bestehende Datei) und bestätige kurz.";
    let (col_2, elapsed_2) = run_live_request(
        &provider,
        claude_container_req(&model, &entry, "prompt-2", prompt_2, Some(container_id)),
        "live-chat-claude-cntr-r2",
    )
    .await;
    let row_2 = col_2.completed.clone().expect("R2 Completed");
    log_row_summary(
        "live-chat-claude-cntr-r2",
        Provider::Claude,
        source,
        &model,
        &col_2,
        &row_2,
        elapsed_2,
    );
    assert!(
        row_2.error.is_none(),
        "[{tag}] R2 Fehler: {:?}",
        row_2.error
    );
    assert_rescued_marker_file(dir.path(), &row_2, &marker, tag);
    assert_no_secret_in_row(&row_2, &api_key, Provider::Claude);

    verify_invalid_container_auto_reset(&provider, &api_key, source, &model, &entry, tag).await;
}
