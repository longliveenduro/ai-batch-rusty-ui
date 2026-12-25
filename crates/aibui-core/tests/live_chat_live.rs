//! Opt-in Live-Verifikation der Live-Chat-SSE-Provider (Gemini, OpenAI, Claude)
//! gegen die echten Provider-APIs.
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
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aibui_core::{
    ClaudeLiveChatProvider, DefaultLiveChatProviderFactory, FileCacheStore, GeminiLiveChatProvider,
    JobRow, JobStatus, JobStore, KeySource, LiveChatEvent, LiveChatEventSink, LiveChatMessage,
    LiveChatProvider, LiveChatRequest, LiveChatRole, LiveChatRunner, LiveChatStreamEvent,
    NoopEventSink, OpenAiLiveChatProvider, Provider, SecretStore, SendLiveChatRequest,
    SharedJobStoreCache, SystemSecretStore, UploadedFile, mask_secrets, sha256_hex,
};
use jiff::Timestamp;
use tokio::sync::{Notify, mpsc};
use uuid::Uuid;

const DEFAULT_GEMINI_MODEL: &str = "gemini-helium";
const DEFAULT_OPENAI_MODEL: &str = "gpt-6-luna";
const DEFAULT_CLAUDE_MODEL: &str = "claude-haiku-5-5";
const DEFAULT_STREAM_TIMEOUT_SECS: u64 = 120;
const CANCEL_WAIT_FOR_DELTA_SECS: u64 = 60;
const CANCEL_FINISH_TIMEOUT_SECS: u64 = 15;
const MIN_THINKING_DELTAS_BEFORE_CANCEL: usize = 3;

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

/// Erzeugt ein kleines, standardkonformes PDF 1.4 mit genau einer Textseite.
fn build_minimal_pdf(lines: &[String]) -> Vec<u8> {
    let mut stream = String::from("BT\n/F1 12 Tf\n72 720 Td\n16 TL\n");
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            stream.push_str("T*\n");
        }
        let _ = writeln!(stream, "({}) Tj", escape_pdf_literal(line));
    }
    stream.push_str("ET\n");

    let objects = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_string(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_string(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
         /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n"
            .to_string(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_string(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{stream}endstream\nendobj\n",
            stream.len()
        ),
    ];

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

#[derive(Default)]
struct CollectedStream {
    thinking_deltas: usize,
    text_deltas: usize,
    thinking_text: String,
    text: String,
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
                LiveChatStreamEvent::Progress { .. } => {}
                LiveChatStreamEvent::ThinkingDelta { text } => {
                    acc.thinking_deltas += 1;
                    acc.thinking_text.push_str(&text);
                }
                LiveChatStreamEvent::TextDelta { text } => {
                    acc.text_deltas += 1;
                    acc.text.push_str(&text);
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
    };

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
