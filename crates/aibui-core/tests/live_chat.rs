//! Offline-Tests für `LiveChatRunner`, Fake-`LiveChatProvider` und alle drei HTTP-SSE-Provider.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aibui_core::gemini::transport::{
    GeminiApiError, GeminiBatchJobInfo, GeminiFileInfo, GeminiTransport,
};
use aibui_core::live_chat::claude::{ClaudeLiveChatConfig, ClaudeLiveChatProvider};
use aibui_core::live_chat::gemini::GeminiLiveChatProvider;
use aibui_core::live_chat::openai::{OpenAiLiveChatConfig, OpenAiLiveChatProvider};
use aibui_core::{
    ArtifactStore, BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest, CoreError,
    ExecutionMode, FileCacheStore, GeminiConfig, GeminiProvider, HttpClientConfig, JobEntry,
    JobEvent, JobEventSink, JobRow, JobRunner, JobStatus, JobStore, LiveChatEvent,
    LiveChatEventSink, LiveChatMessage, LiveChatProvider, LiveChatProviderFactory, LiveChatRequest,
    LiveChatRole, LiveChatRunner, LiveChatStreamEvent, PriceBook, Provider, ProviderFactory,
    SendLiveChatRequest, SharedJobStoreCache, TokenUsage, UploadedFile, estimate_run_cost,
    live_chat_seed_from_job,
};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc::UnboundedSender;

#[derive(Default)]
struct RecordingJobSink(Mutex<Vec<JobEvent>>);

impl JobEventSink for RecordingJobSink {
    fn emit(&self, event: JobEvent) {
        self.0.lock().unwrap().push(event);
    }
}

#[derive(Default)]
struct RecordingChatSink(Mutex<Vec<LiveChatEvent>>);

impl LiveChatEventSink for RecordingChatSink {
    fn emit(&self, event: LiveChatEvent) {
        self.0.lock().unwrap().push(event);
    }
}

enum FakeStreamBehavior {
    Complete {
        thinking: Vec<&'static str>,
        text: Vec<&'static str>,
        usage: TokenUsage,
    },
    HangAfterPartial {
        thinking: Vec<&'static str>,
        text: Vec<&'static str>,
        dropped: Arc<AtomicBool>,
        sent_partial: Arc<tokio::sync::Notify>,
    },
    FailAfterPartial {
        text: Vec<&'static str>,
        message: &'static str,
    },
}

struct DropGuard(Arc<AtomicBool>);

impl Drop for DropGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

struct FakeLiveChatState {
    behaviors: VecDeque<FakeStreamBehavior>,
    received_requests: Vec<LiveChatRequest>,
    uploads: Vec<String>,
}

struct FakeLiveChatProvider {
    provider: Provider,
    state: Arc<Mutex<FakeLiveChatState>>,
}

#[async_trait]
impl LiveChatProvider for FakeLiveChatProvider {
    fn provider(&self) -> Provider {
        self.provider
    }

    async fn upload_file(
        &self,
        filename: &str,
        _bytes: &[u8],
        mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        self.state
            .lock()
            .unwrap()
            .uploads
            .push(filename.to_string());
        Ok(UploadedFile {
            id: format!("remote/{filename}"),
            original_name: filename.to_string(),
            mime_type: mime_type.to_string(),
            sha256: "abc123".to_string(),
        })
    }

    async fn send_message_stream(
        &self,
        request: LiveChatRequest,
        events: UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        let behavior = {
            let mut guard = self.state.lock().unwrap();
            guard.received_requests.push(request.clone());
            guard.behaviors.pop_front().expect("Fake-Verhalten fehlt")
        };

        match behavior {
            FakeStreamBehavior::Complete {
                thinking,
                text,
                usage,
            } => {
                for chunk in thinking {
                    let _ = events.send(LiveChatStreamEvent::ThinkingDelta {
                        text: chunk.to_string(),
                    });
                }
                for chunk in &text {
                    let _ = events.send(LiveChatStreamEvent::TextDelta {
                        text: chunk.to_string(),
                    });
                }
                let completed = JobRow {
                    key: String::new(),
                    prompt: request
                        .messages
                        .last()
                        .map(|m| m.text.clone())
                        .unwrap_or_default(),
                    text: text.concat(),
                    thinking: None,
                    model: request.model,
                    finish: "STOP".to_string(),
                    usage,
                    error: None,
                    secs: Some(1),
                    files: Vec::new(),
                };
                let _ = events.send(LiveChatStreamEvent::Completed {
                    row: Box::new(completed),
                });
                Ok(())
            }
            FakeStreamBehavior::HangAfterPartial {
                thinking,
                text,
                dropped,
                sent_partial,
            } => {
                let _guard = DropGuard(dropped);
                for chunk in thinking {
                    let _ = events.send(LiveChatStreamEvent::ThinkingDelta {
                        text: chunk.to_string(),
                    });
                }
                for chunk in text {
                    let _ = events.send(LiveChatStreamEvent::TextDelta {
                        text: chunk.to_string(),
                    });
                }
                sent_partial.notify_one();
                std::future::pending::<()>().await;
                Ok(())
            }
            FakeStreamBehavior::FailAfterPartial { text, message } => {
                for chunk in text {
                    let _ = events.send(LiveChatStreamEvent::TextDelta {
                        text: chunk.to_string(),
                    });
                }
                let _ = events.send(LiveChatStreamEvent::Failed {
                    message: message.to_string(),
                });
                Err(CoreError::Provider {
                    provider: self.provider.display_name().to_string(),
                    message: message.to_string(),
                })
            }
        }
    }
}

struct FakeLiveChatFactory(Arc<FakeLiveChatProvider>);

impl LiveChatProviderFactory for FakeLiveChatFactory {
    fn create_live_chat(
        &self,
        _provider: Provider,
    ) -> Result<Arc<dyn LiveChatProvider>, CoreError> {
        Ok(Arc::clone(&self.0) as Arc<dyn LiveChatProvider>)
    }
}

struct RecordingBatchFactory {
    poll_calls: Arc<AtomicUsize>,
}

struct NoopBatchProvider(Arc<AtomicUsize>);

#[async_trait]
impl BatchProvider for NoopBatchProvider {
    fn provider(&self) -> Provider {
        Provider::Gemini
    }
    async fn upload_file(&self, _: &str, _: &[u8], _: &str) -> Result<UploadedFile, CoreError> {
        unreachable!()
    }
    async fn start_batch(&self, _: BatchStartRequest) -> Result<BatchJobHandle, CoreError> {
        unreachable!()
    }
    async fn poll_batch(&self, _: &BatchJobHandle) -> Result<BatchPollResult, CoreError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        unreachable!("Batch-Poller darf Live-Chat niemals pollen!")
    }
    async fn cancel_batch(&self, _: &BatchJobHandle) -> Result<(), CoreError> {
        unreachable!()
    }
}

impl ProviderFactory for RecordingBatchFactory {
    fn create(&self, _provider: Provider) -> Result<Arc<dyn BatchProvider>, CoreError> {
        Ok(Arc::new(NoopBatchProvider(Arc::clone(&self.poll_calls))))
    }
}

struct RunnerHarness {
    runner: Arc<LiveChatRunner>,
    store: Arc<Mutex<JobStore>>,
    state: Arc<Mutex<FakeLiveChatState>>,
    job_sink: Arc<RecordingJobSink>,
    chat_sink: Arc<RecordingChatSink>,
}

fn make_runner(provider: Provider, behaviors: Vec<FakeStreamBehavior>) -> RunnerHarness {
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let state = Arc::new(Mutex::new(FakeLiveChatState {
        behaviors: VecDeque::from(behaviors),
        received_requests: Vec::new(),
        uploads: Vec::new(),
    }));
    let fake = Arc::new(FakeLiveChatProvider {
        provider,
        state: Arc::clone(&state),
    });
    let job_sink = Arc::new(RecordingJobSink::default());
    let chat_sink = Arc::new(RecordingChatSink::default());
    let runner = Arc::new(LiveChatRunner::new(
        Arc::clone(&store),
        Arc::new(FakeLiveChatFactory(fake)),
        job_sink.clone(),
        chat_sink.clone(),
    ));
    RunnerHarness {
        runner,
        store,
        state,
        job_sink,
        chat_sink,
    }
}

#[tokio::test]
async fn runner_handles_multi_turn_thinking_persistence_and_standard_pricing() {
    let RunnerHarness {
        runner,
        store,
        state,
        job_sink,
        chat_sink,
    } = make_runner(
        Provider::Gemini,
        vec![
            FakeStreamBehavior::Complete {
                thinking: vec!["Schritt 1. ", "Schritt 2."],
                text: vec!["Antwort "],
                usage: TokenUsage {
                    input: 1_000_000,
                    cached: 0,
                    thinking: 0,
                    output: 1_000_000,
                    tool: 0,
                    raw: Value::Null,
                },
            },
            FakeStreamBehavior::Complete {
                thinking: vec!["Weiterdenken"],
                text: vec!["Antwort "],
                usage: TokenUsage::default(),
            },
        ],
    );

    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("kontext.pdf");
    std::fs::write(&pdf, b"%PDF-1.4").unwrap();

    let task1 = runner
        .start_turn(SendLiveChatRequest {
            session_id: None,
            provider: Provider::Gemini,
            model: "gemini-4-carbon".to_string(),
            label: "Mein Live-Chat".to_string(),
            system: "Sei präzise.".to_string(),
            file_paths: vec![pdf.display().to_string()],
            think: "high".to_string(),
            max_out: 8192,
            seed_turns: Vec::new(),
            prompt: "Erste Frage".to_string(),
        })
        .await
        .unwrap();
    let session_id = task1.session_id.clone();
    assert!(session_id.starts_with("live/"));
    assert_eq!(task1.row_key, "prompt-1");
    Arc::clone(&runner).stream_turn(task1).await;

    let task2 = runner
        .start_turn(SendLiveChatRequest {
            session_id: Some(session_id.clone()),
            provider: Provider::Gemini,
            model: "gemini-4-carbon".to_string(),
            label: "Mein Live-Chat".to_string(),
            system: "Sei präzise.".to_string(),
            file_paths: vec![pdf.display().to_string()],
            think: "high".to_string(),
            max_out: 8192,
            seed_turns: Vec::new(),
            prompt: "Zweite Frage".to_string(),
        })
        .await
        .unwrap();
    assert_eq!(task2.row_key, "prompt-2");
    Arc::clone(&runner).stream_turn(task2).await;

    let reqs = &state.lock().unwrap().received_requests;
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].files.len(), 1);
    assert_eq!(reqs[1].messages.len(), 3);
    assert_eq!(reqs[1].messages[0].role, LiveChatRole::User);
    assert_eq!(reqs[1].messages[1].role, LiveChatRole::Assistant);
    assert_eq!(reqs[1].messages[2].text, "Zweite Frage");

    let saved = store.lock().unwrap().get_job(&session_id).unwrap().unwrap();
    assert_eq!(saved.mode, ExecutionMode::LiveChat);
    assert_eq!(saved.status, JobStatus::Succeeded);
    assert_eq!(saved.rows.len(), 2);
    assert_eq!(
        saved.rows[0].thinking.as_deref(),
        Some("Schritt 1. Schritt 2.")
    );
    assert_eq!(saved.rows[1].thinking.as_deref(), Some("Weiterdenken"));

    let est = estimate_run_cost(&PriceBook::built_in(), &saved).unwrap();
    // Gemini Carbon ab 01.12.2026: Standardtarif 1.0x = (4 + 20) = 24 USD (kein Batch-Rabatt)
    assert_eq!(est.total_usd.to_string(), "24");
    assert!(!job_sink.0.lock().unwrap().is_empty());
    assert!(
        chat_sink
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::ThinkingDelta { .. }))
    );
}

#[tokio::test]
async fn runner_cancels_stream_drops_future_saves_partial_and_allows_continuation() {
    let dropped = Arc::new(AtomicBool::new(false));
    let sent_partial = Arc::new(tokio::sync::Notify::new());
    let RunnerHarness {
        runner,
        store,
        state,
        chat_sink,
        ..
    } = make_runner(
        Provider::OpenAi,
        vec![
            FakeStreamBehavior::HangAfterPartial {
                thinking: vec!["Erste ", "Überlegung"],
                text: vec!["Halbe ", "Antwort"],
                dropped: Arc::clone(&dropped),
                sent_partial: Arc::clone(&sent_partial),
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["Antwort "],
                usage: TokenUsage::default(),
            },
        ],
    );

    let task = runner
        .start_turn(SendLiveChatRequest {
            session_id: None,
            provider: Provider::OpenAi,
            model: "gpt-6.3-astra".to_string(),
            label: "Abbruch-Test".to_string(),
            system: String::new(),
            file_paths: Vec::new(),
            think: "medium".to_string(),
            max_out: 4096,
            seed_turns: Vec::new(),
            prompt: "Lange Frage".to_string(),
        })
        .await
        .unwrap();
    let session_id = task.session_id.clone();

    let runner_clone = Arc::clone(&runner);
    let handle = tokio::spawn(async move {
        runner_clone.stream_turn(task).await;
    });

    sent_partial.notified().await;
    // Kurzes Warten, damit der Runner die bereits gepushten Deltas aus dem Channel liest.
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(runner.cancel(&session_id));
    handle.await.unwrap();

    assert!(
        dropped.load(Ordering::SeqCst),
        "Stream-Future wurde nicht gedroppt"
    );
    let saved = store.lock().unwrap().get_job(&session_id).unwrap().unwrap();
    assert_eq!(saved.status, JobStatus::Cancelled);
    assert_eq!(saved.rows.len(), 1);
    assert_eq!(saved.rows[0].finish, "CANCELLED");
    assert_eq!(saved.rows[0].text, "Halbe Antwort");
    assert_eq!(saved.rows[0].thinking.as_deref(), Some("Erste Überlegung"));
    assert!(
        chat_sink
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::Cancelled { .. }))
    );

    // Fortsetzung nach Abbruch klappt nahtlos.
    let task2 = runner
        .start_turn(SendLiveChatRequest {
            session_id: Some(session_id.clone()),
            provider: Provider::OpenAi,
            model: "gpt-6.3-astra".to_string(),
            label: "Abbruch-Test".to_string(),
            system: String::new(),
            file_paths: Vec::new(),
            think: "medium".to_string(),
            max_out: 4096,
            seed_turns: Vec::new(),
            prompt: "Nächste Frage".to_string(),
        })
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(task2).await;

    let reqs = &state.lock().unwrap().received_requests;
    assert_eq!(reqs[1].messages.len(), 3);
    assert_eq!(reqs[1].messages[1].text, "Halbe Antwort");
}

#[tokio::test]
async fn runner_masks_secrets_on_failure_and_keeps_partial_text() {
    let secret = "sk-proj-UltraSecretKey1234567890";
    let RunnerHarness {
        runner,
        store,
        chat_sink,
        ..
    } = make_runner(
        Provider::Claude,
        vec![FakeStreamBehavior::FailAfterPartial {
            text: vec!["Bisheriger Text"],
            message: "Fehler mit Bearer sk-proj-UltraSecretKey1234567890",
        }],
    );

    let task = runner
        .start_turn(SendLiveChatRequest {
            session_id: None,
            provider: Provider::Claude,
            model: "claude-sonnet-5-5".to_string(),
            label: "Fehler-Test".to_string(),
            system: String::new(),
            file_paths: Vec::new(),
            think: "Standard".to_string(),
            max_out: 4096,
            seed_turns: Vec::new(),
            prompt: "Bitte".to_string(),
        })
        .await
        .unwrap();
    let session_id = task.session_id.clone();
    Arc::clone(&runner).stream_turn(task).await;

    let saved = store.lock().unwrap().get_job(&session_id).unwrap().unwrap();
    assert_eq!(saved.status, JobStatus::Failed);
    assert_eq!(saved.rows[0].text, "Bisheriger Text");
    assert_eq!(saved.rows[0].finish, "FAILED");
    let err_str = saved.rows[0].error.as_ref().unwrap().to_string();
    assert!(
        !err_str.contains(secret),
        "Key darf nicht im Fehler stehen: {err_str}"
    );
    assert!(chat_sink.0.lock().unwrap().iter().any(
        |ev| matches!(ev, LiveChatEvent::Failed { message, .. } if !message.contains(secret))
    ));
}

#[tokio::test]
async fn seed_from_batch_creates_new_live_chat_only_on_send_and_keeps_batch_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let kept = dir.path().join("da.pdf");
    std::fs::write(&kept, b"%PDF").unwrap();
    let missing = dir.path().join("weg.pdf");

    let batch_entry = JobEntry {
        name: "batches/source-1".to_string(),
        provider: Provider::Gemini,
        mode: ExecutionMode::Batch,
        label: "Batch Analyse".to_string(),
        model: "gemini-4-carbon".to_string(),
        files: vec!["da.pdf".to_string(), "weg.pdf".to_string()],
        file_paths: vec![kept.display().to_string(), missing.display().to_string()],
        prompts: BTreeMap::from([("prompt-1".to_string(), "Fasse zusammen".to_string())]),
        system: "Kurz".to_string(),
        think: "high".to_string(),
        max_out: 32_768,
        cache: None,
        code: Some(false),
        interactions: None,
        description: None,
        created: "2026-12-20T10:00:00".to_string(),
        status: JobStatus::Succeeded,
        provider_state: Some("JOB_STATE_SUCCEEDED".to_string()),
        api_model: None,
        error: None,
        rows: vec![JobRow {
            key: "prompt-1".to_string(),
            prompt: "Fasse zusammen".to_string(),
            text: "Kurze Zusammenfassung.".to_string(),
            thinking: Some("Analyse".to_string()),
            model: "gemini-4-carbon".to_string(),
            finish: "STOP".to_string(),
            usage: TokenUsage::default(),
            error: None,
            secs: Some(4),
            files: Vec::new(),
        }],
    };

    let seed = live_chat_seed_from_job(&batch_entry, "prompt-1", Path::is_file).unwrap();
    assert_eq!(seed.file_paths, vec![kept.display().to_string()]);
    assert_eq!(seed.missing_files, vec!["weg.pdf".to_string()]);
    assert_eq!(seed.turns.len(), 1);
    assert_eq!(seed.turns[0].thinking.as_deref(), Some("Analyse"));
    assert!(seed.note.contains("weg.pdf"));

    let RunnerHarness {
        runner,
        store,
        state,
        ..
    } = make_runner(
        Provider::Gemini,
        vec![FakeStreamBehavior::Complete {
            thinking: Vec::new(),
            text: vec!["Antwort "],
            usage: TokenUsage::default(),
        }],
    );
    store.lock().unwrap().upsert_job(&batch_entry).unwrap();

    let task = runner
        .start_turn(SendLiveChatRequest {
            session_id: None,
            provider: seed.provider,
            model: seed.model,
            label: seed.label,
            system: seed.system,
            file_paths: seed.file_paths,
            think: seed.think,
            max_out: seed.max_out,
            seed_turns: seed.turns,
            prompt: "Vertiefe Punkt 1".to_string(),
        })
        .await
        .unwrap();
    let chat_id = task.session_id.clone();
    Arc::clone(&runner).stream_turn(task).await;

    let orig = store
        .lock()
        .unwrap()
        .get_job("batches/source-1")
        .unwrap()
        .unwrap();
    assert_eq!(orig.rows.len(), 1);
    assert_eq!(orig.mode, ExecutionMode::Batch);

    let chat = store.lock().unwrap().get_job(&chat_id).unwrap().unwrap();
    assert_eq!(chat.mode, ExecutionMode::LiveChat);
    assert_eq!(chat.rows.len(), 2);
    assert_eq!(state.lock().unwrap().received_requests[0].messages.len(), 3);
}

#[tokio::test]
async fn batch_job_runner_ignores_running_live_chat_sessions() {
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let poll_calls = Arc::new(AtomicUsize::new(0));
    let batch_runner = JobRunner::new(
        Arc::clone(&store),
        Arc::new(RecordingBatchFactory {
            poll_calls: Arc::clone(&poll_calls),
        }),
        Arc::new(RecordingJobSink::default()),
        ArtifactStore::new(tempfile::tempdir().unwrap().path()),
    );

    let live_entry = JobEntry {
        name: "live/running-1".to_string(),
        provider: Provider::Gemini,
        mode: ExecutionMode::LiveChat,
        label: "Streaming".to_string(),
        model: "gemini-4-carbon".to_string(),
        files: Vec::new(),
        file_paths: Vec::new(),
        prompts: BTreeMap::from([("prompt-1".to_string(), "Hi".to_string())]),
        system: String::new(),
        think: "Standard".to_string(),
        max_out: 4096,
        cache: None,
        code: None,
        interactions: None,
        description: None,
        created: "2026-12-25T10:00:00".to_string(),
        status: JobStatus::Running,
        provider_state: Some("streaming".to_string()),
        api_model: None,
        error: None,
        rows: Vec::new(),
    };
    store.lock().unwrap().upsert_job(&live_entry).unwrap();

    batch_runner.poll_running_jobs().await;
    batch_runner.poll_job("live/running-1", true).await.unwrap();
    assert_eq!(poll_calls.load(Ordering::SeqCst), 0);
    assert!(batch_runner.cancel_job("live/running-1").await.is_err());
}

// ---------- Lokale HTTP-SSE-Mock-Server-Tests ----------

#[derive(Clone)]
struct CapturedRequest {
    request_line: String,
    headers: BTreeMap<String, String>,
    body: String,
}

async fn read_http_request(socket: &mut tokio::net::TcpStream) -> CapturedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = socket.read(&mut chunk).await.unwrap();
        assert!(n > 0, "Verbindung geschlossen vor Header-Ende");
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    while buf.len() < header_end + content_len {
        let n = socket.read(&mut chunk).await.unwrap();
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buf[header_end..]).into_owned();
    CapturedRequest {
        request_line,
        headers,
        body,
    }
}

async fn spawn_mock_server(
    responses: Vec<(u16, &'static str, String)>,
) -> (String, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_srv = Arc::clone(&captured);

    tokio::spawn(async move {
        for (status, content_type, body) in responses {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let req = read_http_request(&mut socket).await;
            captured_srv.lock().unwrap().push(req);
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(resp.as_bytes()).await;
            let _ = socket.shutdown().await;
        }
    });

    (format!("http://{addr}"), captured)
}

struct FakeGeminiUploader;

#[async_trait]
impl GeminiTransport for FakeGeminiUploader {
    async fn upload_file(
        &self,
        display_name: &str,
        _: &[u8],
        mime_type: &str,
    ) -> Result<GeminiFileInfo, GeminiApiError> {
        Ok(GeminiFileInfo {
            name: "files/g-up-1".to_string(),
            uri: Some(format!("https://example.test/files/{display_name}")),
            mime_type: Some(mime_type.to_string()),
            state: Some("ACTIVE".to_string()),
            expiration_time: None,
        })
    }
    async fn get_file(&self, name: &str) -> Result<GeminiFileInfo, GeminiApiError> {
        Ok(GeminiFileInfo {
            name: name.to_string(),
            uri: Some("https://example.test/files/g-up-1".to_string()),
            mime_type: Some("application/pdf".to_string()),
            state: Some("ACTIVE".to_string()),
            expiration_time: None,
        })
    }
    async fn download_file(&self, _: &str) -> Result<Vec<u8>, GeminiApiError> {
        unreachable!()
    }
    async fn create_batch(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<GeminiBatchJobInfo, GeminiApiError> {
        unreachable!()
    }
    async fn get_batch(&self, _: &str) -> Result<GeminiBatchJobInfo, GeminiApiError> {
        unreachable!()
    }
    async fn cancel_batch(&self, _: &str) -> Result<(), GeminiApiError> {
        unreachable!()
    }
    async fn create_interaction(&self, _: Value) -> Result<Value, GeminiApiError> {
        unreachable!()
    }
    async fn get_interaction(&self, _: &str) -> Result<Value, GeminiApiError> {
        unreachable!()
    }
    async fn cancel_interaction(&self, _: &str) -> Result<(), GeminiApiError> {
        unreachable!()
    }
    async fn generate_content_quick(&self, _: &str, _: Value) -> Result<Value, GeminiApiError> {
        unreachable!()
    }
}

fn make_cache() -> Arc<dyn FileCacheStore> {
    Arc::new(SharedJobStoreCache::new(Arc::new(Mutex::new(
        JobStore::open_in_memory().unwrap(),
    ))))
}

#[tokio::test]
async fn gemini_sse_streams_thinking_text_usage_and_prefix_order() {
    let sse = concat!(
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"thought\":true,\"text\":\"Denk \"}]}}],\"modelVersion\":\"gemini-4-carbon-001\"}\r\n\r\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hallo \"}]}}]}\r\n\r\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Welt!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":20,\"cachedContentTokenCount\":5,\"thoughtsTokenCount\":7,\"candidatesTokenCount\":12}}\r\n\r\n",
    );
    let (base_url, captured) =
        spawn_mock_server(vec![(200, "text/event-stream", sse.to_string())]).await;

    let cache = make_cache();
    let dir = tempfile::tempdir().unwrap();
    let uploader = GeminiProvider::with_transport(
        Arc::new(FakeGeminiUploader),
        GeminiConfig::default(),
        Arc::clone(&cache),
        dir.path(),
    );
    let provider = GeminiLiveChatProvider::with_uploader(
        "gem-secret-key",
        &base_url,
        &HttpClientConfig::streaming().without_ipv4_first(),
        uploader,
    )
    .unwrap();
    let file = provider
        .upload_file("bericht.pdf", b"%PDF", "application/pdf")
        .await
        .unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "gemini-4-carbon".to_string(),
                system: "Systemregel".to_string(),
                files: vec![file],
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Hallo".to_string(),
                }],
                thinking_effort: Some("high".to_string()),
                max_output_tokens: 4096,
            },
            tx,
        )
        .await
        .unwrap();

    let req = &captured.lock().unwrap()[0];
    assert!(req.request_line.contains(":streamGenerateContent?alt=sse"));
    assert!(!req.request_line.contains("gem-secret-key"));
    assert_eq!(
        req.headers.get("x-goog-api-key").map(String::as_str),
        Some("gem-secret-key")
    );
    let parsed: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(
        parsed["generation_config"]["thinking_config"]["include_thoughts"],
        true
    );
    assert_eq!(
        parsed["generation_config"]["thinking_config"]["thinking_level"],
        "high"
    );
    assert!(parsed["contents"][0]["parts"][0].get("file_data").is_some());
    assert_eq!(parsed["contents"][0]["parts"][1]["text"], "Hallo");

    let mut events = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        events.push(ev);
    }
    assert!(matches!(
        &events[0],
        LiveChatStreamEvent::ThinkingDelta { text } if text == "Denk "
    ));
    let Some(LiveChatStreamEvent::Completed { row }) = events.last() else {
        panic!("Completed fehlt");
    };
    assert_eq!(row.text, "Hallo Welt!");
    assert_eq!(row.thinking.as_deref(), Some("Denk "));
    assert_eq!(row.model, "gemini-4-carbon-001");
    assert_eq!(row.usage.input, 20);
    assert_eq!(row.usage.cached, 5);
    assert_eq!(row.usage.thinking, 7);
    assert_eq!(row.usage.output, 12);
}

#[tokio::test]
async fn openai_upload_cache_and_sse_streaming_work() {
    let upload_resp = json!({ "id": "file-oa-1", "status": "processed" }).to_string();
    let sse = concat!(
        "event: response.reasoning_summary_text.delta\ndata: {\"delta\":\"Plan A\"}\n\n",
        "event: response.reasoning_summary_part.done\ndata: {}\n\n",
        "event: response.reasoning_summary_text.delta\ndata: {\"delta\":\"Plan B\"}\n\n",
        "event: response.output_text.delta\ndata: {\"delta\":\"Antwort \"}\n\n",
        "event: response.output_text.delta\ndata: {\"delta\":\"OK\"}\n\n",
        "event: response.completed\ndata: {\"response\":{\"model\":\"gpt-6.3-astra-2026\",\"status\":\"completed\",\"usage\":{\"input_tokens\":100,\"input_tokens_details\":{\"cached_tokens\":30},\"output_tokens\":40,\"output_tokens_details\":{\"reasoning_tokens\":15}}}}\n\n",
    );
    let (base_url, captured) = spawn_mock_server(vec![
        (200, "application/json", upload_resp),
        (
            200,
            "application/json",
            json!({ "id": "file-oa-1", "status": "processed" }).to_string(),
        ),
        (200, "text/event-stream", sse.to_string()),
    ])
    .await;

    let provider = OpenAiLiveChatProvider::with_config(
        "oa-test-key",
        OpenAiLiveChatConfig {
            base_url,
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
        },
        make_cache(),
    )
    .unwrap();

    let f1 = provider
        .upload_file("bild.png", b"png-bytes", "image/png")
        .await
        .unwrap();
    let f2 = provider
        .upload_file("bild.png", b"png-bytes", "image/png")
        .await
        .unwrap();
    assert_eq!(f1.id, "file-oa-1");
    assert_eq!(f2.id, "file-oa-1");

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "gpt-6.3-astra".to_string(),
                system: "Sei präzise".to_string(),
                files: vec![f1],
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Was siehst du?".to_string(),
                }],
                thinking_effort: Some("high".to_string()),
                max_output_tokens: 4096,
            },
            tx,
        )
        .await
        .unwrap();

    let reqs = captured.lock().unwrap();
    assert!(reqs[0].request_line.starts_with("POST /v1/files"));
    assert!(reqs[0].body.contains("vision"));
    assert!(reqs[1].request_line.starts_with("GET /v1/files/file-oa-1"));
    assert!(reqs[2].request_line.starts_with("POST /v1/responses"));
    assert_eq!(
        reqs[2].headers.get("authorization").map(String::as_str),
        Some("Bearer oa-test-key")
    );
    let body: Value = serde_json::from_str(&reqs[2].body).unwrap();
    assert_eq!(body["input"][0]["content"][0]["type"], "input_image");
    assert_eq!(body["reasoning"]["effort"], "high");

    let mut last = None;
    while let Ok(ev) = rx.try_recv() {
        last = Some(ev);
    }
    let Some(LiveChatStreamEvent::Completed { row }) = last else {
        panic!("Completed fehlt");
    };
    assert_eq!(row.thinking.as_deref(), Some("Plan A\n\nPlan B"));
    assert_eq!(row.text, "Antwort OK");
    assert_eq!(row.usage.input, 100);
    assert_eq!(row.usage.cached, 30);
    assert_eq!(row.usage.thinking, 15);
    assert_eq!(row.usage.output, 25);
}

#[tokio::test]
async fn claude_upload_rejects_office_caches_pdf_and_streams_sse_with_raw_cache_usage() {
    let upload_resp = json!({ "id": "file_c_1", "expires_at": "2099-01-01T00:00:00Z" }).to_string();
    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5-5-2026\",\"usage\":{\"input_tokens\":50,\"cache_read_input_tokens\":20,\"cache_creation_input_tokens\":10,\"cache_creation\":{\"ephemeral_5m_input_tokens\":4,\"ephemeral_1h_input_tokens\":6}}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Prüfe PDF\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Ergebnis\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":30,\"output_tokens_details\":{\"thinking_tokens\":10}}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let (base_url, captured) = spawn_mock_server(vec![
        (200, "application/json", upload_resp),
        (200, "text/event-stream", sse.to_string()),
    ])
    .await;

    let provider = ClaudeLiveChatProvider::with_config(
        "cl-test-key",
        ClaudeLiveChatConfig {
            base_url,
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
        },
        make_cache(),
    )
    .unwrap();

    assert!(
        provider
            .upload_file("tabelle.docx", b"docx", "application/octet-stream")
            .await
            .is_err()
    );
    let file = provider
        .upload_file("dok:1?.pdf", b"%PDF-claude", "application/pdf")
        .await
        .unwrap();
    assert_eq!(file.id, "file_c_1");

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "claude-sonnet-5-5".to_string(),
                system: "Deutsch".to_string(),
                files: vec![file],
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Analysiere".to_string(),
                }],
                thinking_effort: Some("medium".to_string()),
                max_output_tokens: 4096,
            },
            tx,
        )
        .await
        .unwrap();

    let reqs = captured.lock().unwrap();
    assert!(reqs[0].request_line.starts_with("POST /v1/files"));
    assert_eq!(
        reqs[0].headers.get("anthropic-beta").map(String::as_str),
        Some("files-api-2025-04-14")
    );
    assert!(reqs[1].request_line.starts_with("POST /v1/messages"));
    assert_eq!(
        reqs[1].headers.get("x-api-key").map(String::as_str),
        Some("cl-test-key")
    );
    assert_eq!(
        reqs[1].headers.get("anthropic-version").map(String::as_str),
        Some("2023-06-01")
    );
    let body: Value = serde_json::from_str(&reqs[1].body).unwrap();
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["thinking"]["display"], "summarized");
    assert_eq!(body["output_config"]["effort"], "medium");
    assert_eq!(body["messages"][0]["content"][0]["type"], "document");

    let mut last = None;
    while let Ok(ev) = rx.try_recv() {
        last = Some(ev);
    }
    let Some(LiveChatStreamEvent::Completed { row }) = last else {
        panic!("Completed fehlt");
    };
    assert_eq!(row.thinking.as_deref(), Some("Prüfe PDF"));
    assert_eq!(row.text, "Ergebnis");
    assert_eq!(row.usage.input, 80); // 50 + 20 + 10
    assert_eq!(row.usage.cached, 20);
    assert_eq!(row.usage.thinking, 10);
    assert_eq!(row.usage.output, 20); // 30 - 10
    assert_eq!(
        row.usage.raw["cache_creation"]["ephemeral_1h_input_tokens"],
        6
    );
}

#[tokio::test]
async fn sse_http_error_and_read_timeout_return_german_masked_errors() {
    let (err_url, _) = spawn_mock_server(vec![(
        401,
        "application/json",
        json!({ "error": { "type": "auth_error", "message": "Bad key sk-12345678901234567890" } })
            .to_string(),
    )])
    .await;
    let provider = OpenAiLiveChatProvider::with_config(
        "sk-12345678901234567890",
        OpenAiLiveChatConfig {
            base_url: err_url,
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig::quick().without_ipv4_first(),
        },
        make_cache(),
    )
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let err = provider
        .send_message_stream(
            LiveChatRequest {
                model: "gpt-6.3-astra".to_string(),
                system: String::new(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Hi".to_string(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
            },
            tx,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("HTTP 401"));
    assert!(!err.contains("sk-12345678901234567890"));

    // Stummer Server löst Read-Timeout aus.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let mut sockets = Vec::new();
        while let Ok((s, _)) = listener.accept().await {
            sockets.push(s);
        }
    });
    let slow = ClaudeLiveChatProvider::with_config(
        "cl-key",
        ClaudeLiveChatConfig {
            base_url: format!("http://{addr}"),
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig {
                connect_timeout: Duration::from_millis(200),
                read_timeout: Duration::from_millis(150),
                overall_timeout: Duration::from_millis(500),
                ..HttpClientConfig::default().without_ipv4_first()
            },
        },
        make_cache(),
    )
    .unwrap();
    let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
    let timeout_err = slow
        .send_message_stream(
            LiveChatRequest {
                model: "claude-sonnet-5-5".to_string(),
                system: String::new(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Warten".to_string(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
            },
            tx2,
        )
        .await
        .unwrap_err()
        .to_string();
    srv.abort();
    assert!(timeout_err.contains("Zeitüberschreitung"));
}
