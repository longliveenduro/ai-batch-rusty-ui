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
    ArtifactStore, BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest,
    CLAUDE_CACHE_TTL, CLAUDE_CODE_EXECUTION_TOOL_TYPE, CLAUDE_FILE_TTL,
    CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS, CoreError, ExecutionMode, FileCacheStore, GeminiConfig,
    GeminiProvider, HttpClientConfig, JobEntry, JobEvent, JobEventSink, JobNamer, JobRow,
    JobRunner, JobStatus, JobStore, LabelChoice, LiveChatEvent, LiveChatEventSink, LiveChatMessage,
    LiveChatProvider, LiveChatProviderFactory, LiveChatRequest, LiveChatRole, LiveChatRunner,
    LiveChatStreamEvent, PriceBook, Provider, ProviderFactory, RetryLiveChatRequest, RowFile,
    SendLiveChatRequest, SharedJobStoreCache, TokenUsage, UploadedFile, choose_label,
    estimate_run_cost, live_chat_seed_from_job,
};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jiff::{SignedDuration, Timestamp};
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
                    replay_steps: Vec::new(),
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

struct FakeLiveChatFactory {
    provider: Arc<FakeLiveChatProvider>,
    namer: Mutex<Option<Arc<dyn JobNamer>>>,
    namer_error: Mutex<Option<String>>,
}

impl LiveChatProviderFactory for FakeLiveChatFactory {
    fn create_live_chat(
        &self,
        _provider: Provider,
    ) -> Result<Arc<dyn LiveChatProvider>, CoreError> {
        Ok(Arc::clone(&self.provider) as Arc<dyn LiveChatProvider>)
    }

    fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
        if let Some(msg) = self.namer_error.lock().unwrap().clone() {
            return Err(CoreError::Provider {
                provider: "Gemini".to_string(),
                message: msg,
            });
        }
        Ok(self.namer.lock().unwrap().clone())
    }
}

struct BlockingFakeNamer {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    result: Mutex<Option<Result<String, CoreError>>>,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl JobNamer for BlockingFakeNamer {
    async fn choose_job_label(
        &self,
        typed: &str,
        provider: Provider,
        mode: ExecutionMode,
        prompts: &[String],
        auto_enabled: bool,
        config: &aibui_core::AutoNameConfig,
    ) -> LabelChoice {
        let generator = || self.generate_job_name(prompts, config);
        choose_label(
            typed,
            provider,
            mode,
            &jiff::ZonedDateTime::now(),
            auto_enabled,
            Some(generator),
        )
        .await
    }

    async fn generate_job_name(
        &self,
        _prompts: &[String],
        _config: &aibui_core::AutoNameConfig,
    ) -> Result<String, CoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.started.notify_one();
        self.release.notified().await;
        self.result
            .lock()
            .unwrap()
            .take()
            .unwrap_or_else(|| Ok("Auto-Titel".to_string()))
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
    _tmp: tempfile::TempDir,
    runner: Arc<LiveChatRunner>,
    store: Arc<Mutex<JobStore>>,
    state: Arc<Mutex<FakeLiveChatState>>,
    factory: Arc<FakeLiveChatFactory>,
    job_sink: Arc<RecordingJobSink>,
    chat_sink: Arc<RecordingChatSink>,
}

fn make_runner(provider: Provider, behaviors: Vec<FakeStreamBehavior>) -> RunnerHarness {
    let tmp = tempfile::tempdir().unwrap();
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
    let factory = Arc::new(FakeLiveChatFactory {
        provider: fake,
        namer: Mutex::new(None),
        namer_error: Mutex::new(None),
    });
    let job_sink = Arc::new(RecordingJobSink::default());
    let chat_sink = Arc::new(RecordingChatSink::default());
    let runner = Arc::new(LiveChatRunner::new(
        Arc::clone(&store),
        Arc::clone(&factory) as Arc<dyn LiveChatProviderFactory>,
        job_sink.clone(),
        chat_sink.clone(),
        ArtifactStore::new(tmp.path()),
    ));
    RunnerHarness {
        _tmp: tmp,
        runner,
        store,
        state,
        factory,
        job_sink,
        chat_sink,
    }
}

fn simple_send_req(
    session_id: Option<String>,
    provider: Provider,
    model: &str,
    label: &str,
    prompt: &str,
) -> SendLiveChatRequest {
    SendLiveChatRequest {
        session_id,
        provider,
        model: model.to_string(),
        label: label.to_string(),
        system: String::new(),
        file_paths: Vec::new(),
        think: "medium".to_string(),
        max_out: 4096,
        cache: false,
        code: false,
        seed_turns: Vec::new(),
        prompt: prompt.to_string(),
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    }
}

fn simple_retry_req(session_id: &str, provider: Provider, model: &str) -> RetryLiveChatRequest {
    RetryLiveChatRequest {
        session_id: session_id.to_string(),
        provider,
        model: model.to_string(),
        system: "Ausführlicher".to_string(),
        file_paths: Vec::new(),
        think: "high".to_string(),
        max_out: 8192,
        cache: false,
        code: false,
    }
}

async fn wait_for_condition(mut pred: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if pred() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    false
}

#[tokio::test]
async fn runner_handles_multi_turn_thinking_persistence_and_standard_pricing() {
    let RunnerHarness {
        runner,
        store,
        state,
        job_sink,
        chat_sink,
        ..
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

    let mut req1 = simple_send_req(
        None,
        Provider::Gemini,
        "gemini-4-carbon",
        "Mein Live-Chat",
        "Erste Frage",
    );
    req1.system = "Sei präzise.".to_string();
    req1.file_paths = vec![pdf.display().to_string()];
    req1.think = "high".to_string();
    req1.max_out = 8192;
    let task1 = runner.start_turn(req1).await.unwrap();
    let session_id = task1.session_id.clone();
    assert!(session_id.starts_with("live/"));
    assert_eq!(task1.row_key, "prompt-1");
    Arc::clone(&runner).stream_turn(task1).await;

    let mut req2 = simple_send_req(
        Some(session_id.clone()),
        Provider::Gemini,
        "gemini-4-carbon",
        "Mein Live-Chat",
        "Zweite Frage",
    );
    req2.system = "Sei präzise.".to_string();
    req2.file_paths = vec![pdf.display().to_string()];
    req2.think = "high".to_string();
    req2.max_out = 8192;
    let task2 = runner.start_turn(req2).await.unwrap();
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
            cache: false,
            code: false,
            seed_turns: Vec::new(),
            prompt: "Lange Frage".to_string(),
            auto_name: false,
            name_model: String::new(),
            name_think: String::new(),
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
            cache: false,
            code: false,
            seed_turns: Vec::new(),
            prompt: "Nächste Frage".to_string(),
            auto_name: false,
            name_model: String::new(),
            name_think: String::new(),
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
            cache: false,
            code: false,
            seed_turns: Vec::new(),
            prompt: "Bitte".to_string(),
            auto_name: false,
            name_model: String::new(),
            name_think: String::new(),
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
        container_id: None,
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
            replay_steps: Vec::new(),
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
            cache: seed.cache,
            code: seed.code,
            seed_turns: seed.turns,
            prompt: "Vertiefe Punkt 1".to_string(),
            auto_name: false,
            name_model: String::new(),
            name_think: String::new(),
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
        container_id: None,
        error: None,
        rows: Vec::new(),
    };
    store.lock().unwrap().upsert_job(&live_entry).unwrap();

    batch_runner.poll_running_jobs().await;
    batch_runner.poll_job("live/running-1", true).await.unwrap();
    assert_eq!(poll_calls.load(Ordering::SeqCst), 0);
    assert!(batch_runner.cancel_job("live/running-1").await.is_err());
}

#[tokio::test]
async fn auto_naming_runs_non_blocking_and_updates_label_via_events() {
    let h = make_runner(
        Provider::Gemini,
        vec![
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["Schnelle Antwort"],
                usage: TokenUsage::default(),
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["Zweite Antwort"],
                usage: TokenUsage::default(),
            },
        ],
    );
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    *h.factory.namer.lock().unwrap() = Some(Arc::new(BlockingFakeNamer {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
        result: Mutex::new(Some(Ok("„Kurzer Chat-Titel“.".to_string()))),
        calls: Arc::clone(&calls),
    }));

    let mut first_req = simple_send_req(
        None,
        Provider::Gemini,
        "gemini-4-carbon",
        "   ",
        "Erkläre Tokio-Channels",
    );
    first_req.auto_name = true;
    first_req.name_model = "gemini-3.5-flash-lite".to_string();
    first_req.name_think = "low".to_string();
    let task = h.runner.start_turn(first_req).await.unwrap();
    let session_id = task.session_id.clone();

    // Stream schließt sofort ab, obwohl der Namer noch blockiert ist.
    Arc::clone(&h.runner).stream_turn(task).await;
    assert!(
        h.chat_sink
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::Completed { .. }))
    );

    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .expect("Auto-Naming sollte gestartet sein");
    release.notify_one();

    let updated = wait_for_condition(|| {
        h.store
            .lock()
            .unwrap()
            .get_job(&session_id)
            .unwrap()
            .unwrap()
            .label
            == "Kurzer Chat-Titel"
    })
    .await;
    assert!(updated, "Label wurde nicht live aktualisiert");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(h.job_sink.0.lock().unwrap().iter().any(|ev| matches!(
        ev,
        JobEvent::LabelChosen { name, label, generated: true, warning: None, .. }
            if name == &session_id && label == "Kurzer Chat-Titel"
    )));

    // Ab Runde 2 läuft kein Auto-Naming mehr.
    let mut second_req = simple_send_req(
        Some(session_id),
        Provider::Gemini,
        "gemini-4-carbon",
        "",
        "Noch eine Frage",
    );
    second_req.auto_name = true;
    let task2 = h.runner.start_turn(second_req).await.unwrap();
    Arc::clone(&h.runner).stream_turn(task2).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn auto_naming_respects_typed_label_disabled_missing_key_and_manual_rename() {
    let calls = Arc::new(AtomicUsize::new(0));
    let h = make_runner(
        Provider::Gemini,
        vec![
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["A"],
                usage: TokenUsage::default(),
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["B"],
                usage: TokenUsage::default(),
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["C"],
                usage: TokenUsage::default(),
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["D"],
                usage: TokenUsage::default(),
            },
        ],
    );
    let make_req = |label: &str, auto_name: bool| SendLiveChatRequest {
        session_id: None,
        provider: Provider::Gemini,
        model: "gemini-4-carbon".to_string(),
        label: label.to_string(),
        system: String::new(),
        file_paths: Vec::new(),
        think: "Standard".to_string(),
        max_out: 4096,
        cache: false,
        code: false,
        seed_turns: Vec::new(),
        prompt: "Test".to_string(),
        auto_name,
        name_model: String::new(),
        name_think: String::new(),
    };

    // Kein Key (namer = None) -> kein Fehler, kein LabelChosen
    let no_key = make_runner(
        Provider::Gemini,
        vec![FakeStreamBehavior::Complete {
            thinking: Vec::new(),
            text: vec!["A"],
            usage: TokenUsage::default(),
        }],
    );
    let t1 = no_key.runner.start_turn(make_req("", true)).await.unwrap();
    Arc::clone(&no_key.runner).stream_turn(t1).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(
        no_key
            .job_sink
            .0
            .lock()
            .unwrap()
            .iter()
            .all(|ev| !matches!(ev, JobEvent::LabelChosen { .. }))
    );

    // Getippter Titel & auto_name=false rufen Namer nicht auf
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    *h.factory.namer.lock().unwrap() = Some(Arc::new(BlockingFakeNamer {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
        result: Mutex::new(Some(Ok("Überschreibt nie".to_string()))),
        calls: Arc::clone(&calls),
    }));
    let t2 = h
        .runner
        .start_turn(make_req("Eigener Titel", true))
        .await
        .unwrap();
    Arc::clone(&h.runner).stream_turn(t2).await;
    let t3 = h.runner.start_turn(make_req("", false)).await.unwrap();
    Arc::clone(&h.runner).stream_turn(t3).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    // Manuelles Umbenennen während laufendem Auto-Naming wird nicht überschrieben
    let t4 = h.runner.start_turn(make_req("", true)).await.unwrap();
    let s4 = t4.session_id.clone();
    Arc::clone(&h.runner).stream_turn(t4).await;
    tokio::time::timeout(Duration::from_secs(2), started.notified())
        .await
        .unwrap();
    h.store
        .lock()
        .unwrap()
        .update_job_label(&s4, "Manuell umbenannt")
        .unwrap();
    release.notify_one();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        h.store.lock().unwrap().get_job(&s4).unwrap().unwrap().label,
        "Manuell umbenannt"
    );
}

#[tokio::test]
async fn auto_naming_error_emits_warning_without_failing_stream() {
    let h = make_runner(
        Provider::Gemini,
        vec![FakeStreamBehavior::Complete {
            thinking: Vec::new(),
            text: vec!["Läuft trotzdem"],
            usage: TokenUsage::default(),
        }],
    );
    *h.factory.namer_error.lock().unwrap() = Some("429 Quota".to_string());

    let task = h
        .runner
        .start_turn(SendLiveChatRequest {
            session_id: None,
            provider: Provider::Gemini,
            model: "gemini-4-carbon".to_string(),
            label: String::new(),
            system: String::new(),
            file_paths: Vec::new(),
            think: "Standard".to_string(),
            max_out: 4096,
            cache: false,
            code: false,
            seed_turns: Vec::new(),
            prompt: "Hallo".to_string(),
            auto_name: true,
            name_model: String::new(),
            name_think: String::new(),
        })
        .await
        .unwrap();
    let session_id = task.session_id.clone();
    Arc::clone(&h.runner).stream_turn(task).await;

    let mut saw_warning = false;
    for _ in 0..100 {
        if h.job_sink.0.lock().unwrap().iter().any(|ev| {
            matches!(
                ev,
                JobEvent::LabelChosen { name, generated: false, warning: Some(w), .. }
                    if name == &session_id && w.contains("429 Quota")
            )
        }) {
            saw_warning = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(saw_warning, "Warnung bei Naming-Fehler fehlt");
    let saved = h
        .store
        .lock()
        .unwrap()
        .get_job(&session_id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.status, JobStatus::Succeeded);
    assert!(saved.label.starts_with("gemini-"));
}

async fn send_and_stream_simple(
    runner: &Arc<LiveChatRunner>,
    session_id: Option<String>,
    label: &str,
    prompt: &str,
) -> String {
    let task = runner
        .start_turn(simple_send_req(
            session_id,
            Provider::Gemini,
            "gemini-4-carbon",
            label,
            prompt,
        ))
        .await
        .unwrap();
    let id = task.session_id.clone();
    Arc::clone(runner).stream_turn(task).await;
    id
}

async fn retry_and_stream_simple(runner: &Arc<LiveChatRunner>, session_id: &str) -> String {
    let task = runner
        .start_retry_turn(simple_retry_req(
            session_id,
            Provider::Gemini,
            "gemini-4-neon",
        ))
        .await
        .unwrap();
    let row_key = task.row_key.clone();
    Arc::clone(runner).stream_turn(task).await;
    row_key
}

#[tokio::test]
async fn retry_turn_replaces_cancelled_failed_completed_and_recovers_missing_row() {
    let h = make_runner(
        Provider::Gemini,
        vec![
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["Erste stabile Antwort"],
                usage: TokenUsage::default(),
            },
            FakeStreamBehavior::FailAfterPartial {
                text: vec!["Fehlerhafter Teil"],
                message: "HTTP 500",
            },
            FakeStreamBehavior::Complete {
                thinking: vec!["Neu gedacht"],
                text: vec!["Reparierte Antwort"],
                usage: TokenUsage::default(),
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["Verbesserte Antwort"],
                usage: TokenUsage::default(),
            },
        ],
    );

    let session_id = send_and_stream_simple(&h.runner, None, "Retry-Test", "Runde eins").await;
    send_and_stream_simple(
        &h.runner,
        Some(session_id.clone()),
        "Retry-Test",
        "Runde zwei",
    )
    .await;

    // Retry nach FAILED mit geänderten Optionen: Teiltext darf nicht als Assistenten-Turn gesendet werden.
    let retry_key = retry_and_stream_simple(&h.runner, &session_id).await;
    assert_eq!(retry_key, "prompt-2");
    {
        let guard = h.state.lock().unwrap();
        let retry_req = &guard.received_requests[2];
        assert_eq!(retry_req.model, "gemini-4-neon");
        assert_eq!(retry_req.max_output_tokens, 8192);
        assert_eq!(retry_req.messages.len(), 3);
        assert_eq!(retry_req.messages[1].text, "Erste stabile Antwort");
        assert_eq!(retry_req.messages[2].text, "Runde zwei");
    }

    let saved = h
        .store
        .lock()
        .unwrap()
        .get_job(&session_id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.rows.len(), 2);
    assert_eq!(saved.rows[1].text, "Reparierte Antwort");
    assert_eq!(saved.rows[1].thinking.as_deref(), Some("Neu gedacht"));

    // Retry auf Wunsch nach STOP ersetzt erneut in-place.
    retry_and_stream_simple(&h.runner, &session_id).await;
    let saved2 = h
        .store
        .lock()
        .unwrap()
        .get_job(&session_id)
        .unwrap()
        .unwrap();
    assert_eq!(saved2.rows.len(), 2);
    assert_eq!(saved2.rows[1].text, "Verbesserte Antwort");

    // Ungültige Retry-Fälle werden abgelehnt.
    assert!(
        h.runner
            .start_retry_turn(simple_retry_req(
                "live/unbekannt",
                Provider::Gemini,
                "gemini-4-carbon",
            ))
            .await
            .is_err()
    );
    assert!(
        h.runner
            .start_retry_turn(simple_retry_req(
                &session_id,
                Provider::OpenAi,
                "gpt-6.3-astra",
            ))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn recover_interrupted_adds_cancelled_placeholder_row_for_retry() {
    let h = make_runner(
        Provider::Gemini,
        vec![FakeStreamBehavior::Complete {
            thinking: Vec::new(),
            text: vec!["Nach Absturz neu generiert"],
            usage: TokenUsage::default(),
        }],
    );
    let interrupted = JobEntry {
        name: "live/crash-1".to_string(),
        provider: Provider::Gemini,
        mode: ExecutionMode::LiveChat,
        label: "Unterbrochen".to_string(),
        model: "gemini-4-carbon".to_string(),
        files: Vec::new(),
        file_paths: Vec::new(),
        prompts: BTreeMap::from([("prompt-1".to_string(), "Wichtige Frage".to_string())]),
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
        container_id: None,
        error: None,
        rows: Vec::new(),
    };
    h.store.lock().unwrap().upsert_job(&interrupted).unwrap();
    assert_eq!(h.runner.recover_interrupted().unwrap(), 1);

    let recovered = h
        .store
        .lock()
        .unwrap()
        .get_job("live/crash-1")
        .unwrap()
        .unwrap();
    assert_eq!(recovered.status, JobStatus::Cancelled);
    assert_eq!(recovered.rows.len(), 1);
    assert_eq!(recovered.rows[0].key, "prompt-1");
    assert_eq!(recovered.rows[0].finish, "CANCELLED");
    assert_eq!(recovered.rows[0].prompt, "Wichtige Frage");

    let retry = h
        .runner
        .start_retry_turn(RetryLiveChatRequest {
            session_id: "live/crash-1".to_string(),
            provider: Provider::Gemini,
            model: "gemini-4-carbon".to_string(),
            system: String::new(),
            file_paths: Vec::new(),
            think: "Standard".to_string(),
            max_out: 4096,
            cache: false,
            code: false,
        })
        .await
        .unwrap();
    assert_eq!(retry.row_key, "prompt-1");
    Arc::clone(&h.runner).stream_turn(retry).await;
    let final_entry = h
        .store
        .lock()
        .unwrap()
        .get_job("live/crash-1")
        .unwrap()
        .unwrap();
    assert_eq!(final_entry.rows.len(), 1);
    assert_eq!(final_entry.rows[0].text, "Nach Absturz neu generiert");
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

/// SSE-Stream der Interactions API aus den JSON-Ereignissen.
fn interaction_sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|ev| {
            let kind = ev["event_type"].as_str().unwrap();
            format!("event: {kind}\r\ndata: {ev}\r\n\r\n")
        })
        .chain(["event: done\r\ndata: [DONE]\r\n\r\n".to_string()])
        .collect()
}

fn step_start(index: u64, step: Value) -> Value {
    json!({ "event_type": "step.start", "index": index, "step": step })
}

fn step_delta(index: u64, delta: Value) -> Value {
    json!({ "event_type": "step.delta", "index": index, "delta": delta })
}

fn thought_steps(index: u64, summary: &str, signature: &str) -> [Value; 3] {
    [
        step_start(index, json!({ "type": "thought" })),
        step_delta(
            index,
            json!({ "type": "thought_summary", "content": { "type": "text", "text": summary } }),
        ),
        step_delta(
            index,
            json!({ "type": "thought_signature", "signature": signature }),
        ),
    ]
}

fn text_delta(index: u64, text: &str) -> Value {
    step_delta(index, json!({ "type": "text", "text": text }))
}

fn interaction_completed(usage: Value) -> Value {
    json!({ "event_type": "interaction.completed", "interaction": {
        "id": "int_1", "status": "completed", "usage": usage } })
}

fn make_gemini_mock_provider(base_url: &str, data_dir: &Path) -> GeminiLiveChatProvider {
    let uploader = GeminiProvider::with_transport(
        Arc::new(FakeGeminiUploader),
        GeminiConfig::default(),
        make_cache(),
        data_dir,
    );
    GeminiLiveChatProvider::with_uploader(
        "gem-secret-key",
        base_url,
        &HttpClientConfig::streaming().without_ipv4_first(),
        uploader,
    )
    .unwrap()
}

#[tokio::test]
async fn gemini_sse_streams_thinking_text_usage_and_prefix_order() {
    let mut events = vec![
        json!({ "event_type": "interaction.created", "interaction": {
            "id": "int_1", "status": "in_progress", "model": "gemini-4-carbon-001" } }),
        json!({ "event_type": "interaction.status_update", "interaction_id": "int_1",
            "status": "in_progress" }),
    ];
    events.extend(thought_steps(0, "Denk ", "c2ln"));
    events.extend([
        json!({ "event_type": "step.stop", "index": 0 }),
        step_start(1, json!({ "type": "model_output" })),
        text_delta(1, "Hallo "),
        text_delta(1, "Welt!"),
        json!({ "event_type": "step.stop", "index": 1 }),
        interaction_completed(json!({
            "total_input_tokens": 20, "total_cached_tokens": 5,
            "total_thought_tokens": 7, "total_output_tokens": 12 })),
    ]);
    let (base_url, captured) =
        spawn_mock_server(vec![(200, "text/event-stream", interaction_sse(&events))]).await;

    let dir = tempfile::tempdir().unwrap();
    let provider = make_gemini_mock_provider(&base_url, dir.path());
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
                    replay_steps: Vec::new(),
                }],
                thinking_effort: Some("high".to_string()),
                max_output_tokens: 4096,
                enable_prompt_cache: false,
                enable_code_execution: false,
                artifact_entry: None,
                artifact_row_key: None,
                container_id: None,
            },
            tx,
        )
        .await
        .unwrap();

    let req = &captured.lock().unwrap()[0];
    assert_eq!(req.request_line, "POST /v1beta/interactions HTTP/1.1");
    assert_eq!(
        req.headers.get("x-goog-api-key").map(String::as_str),
        Some("gem-secret-key")
    );
    let parsed: Value = serde_json::from_str(&req.body).unwrap();
    assert_eq!(parsed["store"], false);
    assert_eq!(parsed["stream"], true);
    assert_eq!(parsed["system_instruction"], "Systemregel");
    assert_eq!(parsed["cache_control"], json!({ "mode": "off" }));
    assert!(parsed.get("tools").is_none());
    assert_eq!(
        parsed["generation_config"],
        json!({ "max_output_tokens": 4096, "thinking_summaries": "auto",
            "thinking_level": "high" })
    );
    let content = &parsed["input"][0]["content"];
    assert_eq!(parsed["input"][0]["type"], "user_input");
    assert_eq!(content[0]["type"], "document");
    assert_eq!(content[0]["mime_type"], "application/pdf");
    assert_eq!(content[1], json!({ "type": "text", "text": "Hallo" }));

    let events = collect_all_stream_events(&mut rx);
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
    assert_eq!(row.finish, "STOP");
    assert_eq!(row.usage.input, 20);
    assert_eq!(row.usage.cached, 5);
    assert_eq!(row.usage.thinking, 7);
    assert_eq!(row.usage.output, 12);
    assert_eq!(row.replay_steps[0]["signature"], "c2ln");
}

fn simple_gemini_req(session_id: Option<String>, prompt: &str) -> SendLiveChatRequest {
    SendLiveChatRequest {
        provider: Provider::Gemini,
        model: "gemini-4-carbon".to_string(),
        label: "Replay-Test".to_string(),
        ..simple_claude_req(session_id, true, prompt)
    }
}

#[tokio::test]
async fn gemini_runner_replays_thought_signatures_and_keeps_config_across_turns() {
    let turn = |signature: &str, text: &str| {
        let mut events = thought_steps(0, "Plan", signature).to_vec();
        events.extend([
            step_start(1, json!({ "type": "model_output" })),
            text_delta(1, text),
            interaction_completed(json!({ "total_input_tokens": 10 })),
        ]);
        (200, "text/event-stream", interaction_sse(&events))
    };
    let (base_url, captured) = spawn_mock_server(vec![
        turn("c2lnMQ==", "Eins"),
        turn("c2lnMg==", "Zwei"),
        turn("c2lnMw==", "Zwei neu"),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(make_gemini_mock_provider(&base_url, dir.path()));
    let (runner, store) = make_runner_with_provider(provider, dir.path());

    let t1 = runner
        .start_turn(simple_gemini_req(None, "Zähle eins"))
        .await
        .unwrap();
    let session_id = t1.session_id.clone();
    Arc::clone(&runner).stream_turn(t1).await;
    let t2 = runner
        .start_turn(simple_gemini_req(Some(session_id.clone()), "Und zwei?"))
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t2).await;
    let retry = runner
        .start_retry_turn(RetryLiveChatRequest {
            session_id: session_id.clone(),
            provider: Provider::Gemini,
            model: "gemini-4-carbon".to_string(),
            system: "Kurz antworten.".to_string(),
            file_paths: Vec::new(),
            think: "low".to_string(),
            max_out: 4096,
            cache: false,
            code: true,
        })
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(retry).await;

    let bodies: Vec<Value> = captured
        .lock()
        .unwrap()
        .iter()
        .map(|req| serde_json::from_str(&req.body).unwrap())
        .collect();
    assert_eq!(bodies.len(), 3);
    for key in [
        "model",
        "system_instruction",
        "tools",
        "generation_config",
        "cache_control",
    ] {
        assert_eq!(bodies[0][key], bodies[1][key], "{key} muss stabil bleiben");
    }
    assert_eq!(bodies[0]["tools"], json!([{ "type": "code_execution" }]));
    assert_eq!(
        bodies[1]["input"],
        json!([
            { "type": "user_input", "content": [{ "type": "text", "text": "Zähle eins" }] },
            { "type": "thought", "signature": "c2lnMQ==",
              "summary": [{ "type": "text", "text": "Plan" }] },
            { "type": "model_output", "content": [{ "type": "text", "text": "Eins" }] },
            { "type": "user_input", "content": [{ "type": "text", "text": "Und zwei?" }] },
        ])
    );
    assert_eq!(bodies[2]["input"], bodies[1]["input"]);

    let job = load_job(&store, &session_id);
    assert_eq!(job.rows[1].text, "Zwei neu");
    assert_eq!(job.rows[1].replay_steps[0]["signature"], "c2lnMw==");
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
                    replay_steps: Vec::new(),
                }],
                thinking_effort: Some("high".to_string()),
                max_output_tokens: 4096,
                enable_prompt_cache: false,
                enable_code_execution: false,
                artifact_entry: None,
                artifact_row_key: None,
                container_id: None,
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

fn assert_claude_basic_upload_and_headers(reqs: &[CapturedRequest]) -> Value {
    let ttl_secs = CLAUDE_FILE_TTL.as_secs().to_string();
    assert!(reqs[0].request_line.starts_with("POST /v1/files"));
    assert!(!reqs[0].headers.contains_key("anthropic-beta"));
    assert_eq!(
        reqs[0].headers.get("anthropic-version").map(String::as_str),
        Some("2023-06-01")
    );
    assert!(
        reqs[0].body.contains(&format!(
            "name=\"expires_in_seconds\"\r\n\r\n{ttl_secs}\r\n"
        )),
        "Multipart-Upload muss expires_in_seconds={ttl_secs} senden, body={}",
        reqs[0].body
    );
    assert!(reqs[0].body.contains("filename=\"dok_1_.pdf\""));
    assert!(reqs[1].request_line.starts_with("POST /v1/messages"));
    assert!(!reqs[1].headers.contains_key("anthropic-beta"));
    assert_eq!(
        reqs[1].headers.get("x-api-key").map(String::as_str),
        Some("cl-test-key")
    );
    assert_eq!(
        reqs[1].headers.get("anthropic-version").map(String::as_str),
        Some("2023-06-01")
    );
    serde_json::from_str(&reqs[1].body).unwrap()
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

    let dir = tempfile::tempdir().unwrap();
    let provider = ClaudeLiveChatProvider::with_config(
        "cl-test-key",
        ClaudeLiveChatConfig {
            base_url,
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
        },
        make_cache(),
        dir.path(),
    )
    .unwrap();

    assert!(
        provider
            .upload_file("alt.doc", b"doc", "application/octet-stream")
            .await
            .is_err()
    );
    assert!(
        provider
            .upload_file("alt.odt", b"odt", "application/octet-stream")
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
                    replay_steps: Vec::new(),
                }],
                thinking_effort: Some("medium".to_string()),
                max_output_tokens: 4096,
                enable_prompt_cache: false,
                enable_code_execution: false,
                artifact_entry: None,
                artifact_row_key: None,
                container_id: None,
            },
            tx,
        )
        .await
        .unwrap();

    let body = assert_claude_basic_upload_and_headers(&captured.lock().unwrap());
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["thinking"]["display"], "summarized");
    assert_eq!(body["output_config"]["effort"], "medium");
    assert_eq!(body["messages"][0]["content"][0]["type"], "document");
    assert!(
        body["messages"][0]["content"][0]
            .get("cache_control")
            .is_none()
    );
    assert!(body.get("tools").is_none());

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
                    replay_steps: Vec::new(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
                enable_prompt_cache: false,
                enable_code_execution: false,
                artifact_entry: None,
                artifact_row_key: None,
                container_id: None,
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
    let slow_dir = tempfile::tempdir().unwrap();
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
        slow_dir.path(),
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
                    replay_steps: Vec::new(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
                enable_prompt_cache: false,
                enable_code_execution: false,
                artifact_entry: None,
                artifact_row_key: None,
                container_id: None,
            },
            tx2,
        )
        .await
        .unwrap_err()
        .to_string();
    srv.abort();
    assert!(timeout_err.contains("Zeitüberschreitung"));
}

fn image_delta(index: u64, mime_type: &str, data: &str) -> Value {
    step_delta(
        index,
        json!({ "type": "image", "mime_type": mime_type, "data": data }),
    )
}

async fn stream_gemini_once(sse: String, row_key: &str, data_dir: &Path) -> (JobRow, Value) {
    let (base_url, captured) = spawn_mock_server(vec![(200, "text/event-stream", sse)]).await;
    let provider = make_gemini_mock_provider(&base_url, data_dir);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "gemini-4-carbon".to_string(),
                system: String::new(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Plotte".to_string(),
                    replay_steps: Vec::new(),
                }],
                thinking_effort: Some("low".to_string()),
                max_output_tokens: 4096,
                enable_prompt_cache: false,
                enable_code_execution: true,
                artifact_entry: Some("live/gem-art".to_string()),
                artifact_row_key: Some(row_key.to_string()),
                container_id: None,
            },
            tx,
        )
        .await
        .unwrap();
    let row = collect_all_stream_events(&mut rx)
        .into_iter()
        .find_map(|ev| match ev {
            LiveChatStreamEvent::Completed { row } => Some(*row),
            _ => None,
        })
        .expect("Completed-Event erwartet");
    let body = serde_json::from_str(&captured.lock().unwrap()[0].body).unwrap();
    (row, body)
}

#[tokio::test]
async fn gemini_code_execution_saves_inline_images_dedups_handles_errors_and_tool_tokens() {
    let png_bytes = b"\x89PNG\r\n\x1a\nplot-data";
    let png_b64 = STANDARD.encode(png_bytes);
    let thought_b64 = STANDARD.encode(b"thought-image-ignored");
    let sse = interaction_sse(&[
        step_start(0, json!({ "type": "model_output" })),
        text_delta(0, "Rechne…"),
        step_start(1, json!({ "type": "code_execution_call", "id": "call_1" })),
        step_delta(
            1,
            json!({ "type": "code_execution_call",
                "arguments": { "language": "python", "code": "print(1)" } }),
        ),
        step_start(
            2,
            json!({ "type": "code_execution_result", "call_id": "call_1" }),
        ),
        step_delta(
            2,
            json!({ "type": "code_execution_result", "result": "1\n", "is_error": false }),
        ),
        step_start(3, json!({ "type": "thought" })),
        step_delta(
            3,
            json!({ "type": "thought_summary", "content":
                { "type": "image", "mime_type": "image/png", "data": thought_b64 } }),
        ),
        step_delta(
            3,
            json!({ "type": "thought_signature", "signature": "c2ln" }),
        ),
        step_start(4, json!({ "type": "model_output" })),
        image_delta(4, "image/png", &png_b64),
        image_delta(4, "image/png", &png_b64),
        image_delta(4, "image/jpeg", "!!!kein-base64!!!"),
        text_delta(4, "Fertig."),
        interaction_completed(json!({
            "total_input_tokens": 50, "total_output_tokens": 20,
            "total_tool_use_tokens": 120 })),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let (row, body) = stream_gemini_once(sse, "prompt-2", dir.path()).await;

    assert_eq!(body["tools"], json!([{ "type": "code_execution" }]));
    assert_eq!(row.text, "Rechne…\n\nFertig.");
    assert!(row.error.is_none());
    assert_eq!(row.usage.tool, 120);
    assert_eq!(row.files.len(), 2); // 1 dedupliziertes PNG + 1 Base64-Fehler (Thought-Bild ignoriert)
    let replay = serde_json::to_string(&row.replay_steps).unwrap();
    assert!(!replay.contains(&png_b64) && !replay.contains(&thought_b64));
    assert!(replay.contains("code_execution_result") && replay.contains("c2ln"));

    let store = ArtifactStore::new(dir.path());
    let ok_file = &row.files[0];
    assert_eq!(ok_file.name.as_deref(), Some("bild-1.png"));
    assert_eq!(ok_file.error, None);
    let saved_path = store.resolve_artifact_file(ok_file).unwrap();
    assert_eq!(std::fs::read(saved_path).unwrap(), png_bytes);
    assert!(
        row.files[1]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Base64"))
    );
}

#[tokio::test]
async fn gemini_image_only_response_without_text_succeeds() {
    let sse = interaction_sse(&[
        step_start(0, json!({ "type": "model_output" })),
        image_delta(0, "image/png", &STANDARD.encode(b"\x89PNGonly")),
        interaction_completed(json!({})),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let (row, _) = stream_gemini_once(sse, "prompt-1", dir.path()).await;
    assert!(row.text.is_empty());
    assert!(row.error.is_none());
    assert_eq!(row.files.len(), 1);
    assert!(row.replay_steps.is_empty());
}

fn claude_artifact_mock_responses(
    secret: &str,
    pdf_bytes: &[u8],
) -> Vec<(u16, &'static str, String)> {
    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5-5\",\"usage\":{\"input_tokens\":50,\"cache_creation_input_tokens\":100,\"cache_creation\":{\"ephemeral_5m_input_tokens\":0,\"ephemeral_1h_input_tokens\":100}}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Erstelle Report.\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"content\":{\"type\":\"bash_code_execution_result\",\"content\":[{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_out_ok\"},{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_out_ok\"},{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_out_404\"},{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_out_500\"}]}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"content\":{\"type\":\"bash_code_execution_tool_result_error\",\"error_code\":\"execution_time_exceeded\"}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Fertig.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":25,\"cache_creation\":null}}\n\n",
    );
    vec![
        (200, "text/event-stream", sse.to_string()),
        (200, "application/json", json!({ "id": "file_out_ok", "filename": "bericht.pdf" }).to_string()),
        (200, "application/pdf", String::from_utf8_lossy(pdf_bytes).into_owned()),
        (404, "application/json", json!({ "error": { "type": "not_found", "message": format!("fehlt {secret}") } }).to_string()),
        (200, "application/json", json!({ "id": "file_out_500", "filename": "broken.xlsx" }).to_string()),
        (500, "application/json", json!({ "error": { "type": "api_error", "message": format!("boom {secret}") } }).to_string()),
        (200, "text/event-stream", concat!(
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"content\":{\"type\":\"bash_code_execution_result\",\"content\":[{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_out_ok\"}]}}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
        ).to_string()),
    ]
}

fn assert_claude_artifact_row(
    provider: &ClaudeLiveChatProvider,
    row: &JobRow,
    pdf_bytes: &[u8],
    secret: &str,
) {
    assert_eq!(row.text, "Erstelle Report.\n\nFertig.");
    assert!(row.error.is_none());
    assert_eq!(
        row.usage.raw["cache_creation"]["ephemeral_1h_input_tokens"],
        100
    );
    assert_eq!(row.usage.input, 150);
    assert_eq!(row.files.len(), 3);
    assert_eq!(row.files[0].name.as_deref(), Some("bericht.pdf"));
    let resolved = provider
        .artifacts()
        .resolve_artifact_file(&row.files[0])
        .unwrap();
    assert_eq!(std::fs::read(resolved).unwrap(), pdf_bytes);
    let err_404 = row.files[1].error.as_deref().unwrap();
    assert!(err_404.contains("HTTP 404") && !err_404.contains(secret));
    assert_eq!(row.files[2].name.as_deref(), Some("broken.xlsx"));
    let err_500 = row.files[2].error.as_deref().unwrap();
    assert!(err_500.contains("HTTP 500") && !err_500.contains(secret));
}

fn assert_claude_artifact_requests(captured: &Mutex<Vec<CapturedRequest>>, secret: &str) {
    let reqs = captured.lock().unwrap();
    let body: Value = serde_json::from_str(&reqs[0].body).unwrap();
    assert_eq!(CLAUDE_CODE_EXECUTION_TOOL_TYPE, "code_execution_20260521");
    assert_eq!(body["system"], "System");
    assert_eq!(
        body["tools"],
        json!([{ "type": "code_execution_20260521", "name": "code_execution" }])
    );
    let content = body["messages"][0]["content"].as_array().unwrap();
    assert!(content[0].get("cache_control").is_none());
    assert_eq!(
        content[1]["cache_control"],
        json!({ "type": "ephemeral", "ttl": CLAUDE_CACHE_TTL })
    );
    assert!(!reqs[0].headers.contains_key("anthropic-beta"));
    assert_eq!(reqs[1].request_line, "GET /v1/files/file_out_ok HTTP/1.1");
    assert!(!reqs[1].headers.contains_key("anthropic-beta"));
    assert_eq!(
        reqs[2].request_line,
        "GET /v1/files/file_out_ok/content HTTP/1.1"
    );
    assert!(!reqs[2].headers.contains_key("anthropic-beta"));
    assert_eq!(
        reqs[2].headers.get("x-api-key").map(String::as_str),
        Some(secret)
    );
}

fn claude_artifact_input_files() -> Vec<UploadedFile> {
    vec![
        UploadedFile {
            id: "file_in_1".to_string(),
            original_name: "a.pdf".to_string(),
            mime_type: "application/pdf".to_string(),
            sha256: "h1".to_string(),
        },
        UploadedFile {
            id: "file_in_2".to_string(),
            original_name: "b.png".to_string(),
            mime_type: "image/png".to_string(),
            sha256: "h2".to_string(),
        },
    ]
}

fn collect_progress_and_completed(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<LiveChatStreamEvent>,
) -> (usize, JobRow) {
    let mut progress_steps = 0usize;
    let mut completed = None;
    while let Ok(ev) = rx.try_recv() {
        match ev {
            LiveChatStreamEvent::Progress { .. } => progress_steps += 1,
            LiveChatStreamEvent::Completed { row } => completed = Some(*row),
            _ => {}
        }
    }
    (progress_steps, completed.expect("Completed erwartet"))
}

#[tokio::test]
async fn claude_prompt_cache_and_code_execution_download_artifacts_dedup_cache_and_mask_errors() {
    let secret = "sk-ant-SecretKey9876543210";
    let pdf_bytes = b"%PDF-1.4-report";
    let (base_url, captured) =
        spawn_mock_server(claude_artifact_mock_responses(secret, pdf_bytes)).await;

    let dir = tempfile::tempdir().unwrap();
    let provider = ClaudeLiveChatProvider::with_config(
        secret,
        ClaudeLiveChatConfig {
            base_url,
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
        },
        make_cache(),
        dir.path(),
    )
    .unwrap();

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "claude-sonnet-5-5".to_string(),
                system: "System".to_string(),
                files: claude_artifact_input_files(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Erstelle PDF".to_string(),
                    replay_steps: Vec::new(),
                }],
                thinking_effort: Some("medium".to_string()),
                max_output_tokens: 4096,
                enable_prompt_cache: true,
                enable_code_execution: true,
                artifact_entry: Some("live/cl-art".to_string()),
                artifact_row_key: Some("prompt-1".to_string()),
                container_id: None,
            },
            tx,
        )
        .await
        .unwrap();

    let (progress_steps, row) = collect_progress_and_completed(&mut rx);
    assert_eq!(progress_steps, 3);
    assert_claude_artifact_row(&provider, &row, pdf_bytes, secret);
    assert_claude_artifact_requests(&captured, secret);

    let (tx2, mut rx2) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "claude-sonnet-5-5".to_string(),
                system: String::new(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Nur Datei".to_string(),
                    replay_steps: Vec::new(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
                enable_prompt_cache: true,
                enable_code_execution: true,
                artifact_entry: Some("live/cl-art".to_string()),
                artifact_row_key: Some("prompt-1".to_string()),
                container_id: None,
            },
            tx2,
        )
        .await
        .unwrap();
    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 7);
    let body2: Value = serde_json::from_str(&reqs[6].body).unwrap();
    assert!(body2["messages"][0]["content"].is_string());
    let (_, row2) = collect_progress_and_completed(&mut rx2);
    assert!(row2.text.is_empty());
    assert!(row2.error.is_none());
    assert_eq!(row2.files[0].name.as_deref(), Some("bericht.pdf"));
}

#[tokio::test]
async fn claude_live_chat_cache_write_cost_uses_standard_rate() {
    let h_claude = make_runner(
        Provider::Claude,
        vec![
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["Runde 1"],
                usage: TokenUsage {
                    input: 1_000_000,
                    cached: 0,
                    thinking: 0,
                    output: 0,
                    tool: 0,
                    raw: json!({
                        "cache_creation_input_tokens": 500_000,
                        "cache_creation": {
                            "ephemeral_5m_input_tokens": 200_000,
                            "ephemeral_1h_input_tokens": 300_000
                        }
                    }),
                },
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["Runde 2"],
                usage: TokenUsage {
                    input: 1_000_000,
                    cached: 500_000,
                    thinking: 0,
                    output: 0,
                    tool: 0,
                    raw: json!({ "cache_read_input_tokens": 500_000 }),
                },
            },
        ],
    );
    let mut c1 = simple_send_req(
        None,
        Provider::Claude,
        "claude-sonnet-5-5",
        "Claude Cache",
        "Erste Frage",
    );
    c1.cache = true;
    c1.code = true;
    let t1 = h_claude.runner.start_turn(c1).await.unwrap();
    let cl_session = t1.session_id.clone();
    Arc::clone(&h_claude.runner).stream_turn(t1).await;

    let mut c2 = simple_send_req(
        Some(cl_session.clone()),
        Provider::Claude,
        "claude-sonnet-5-5",
        "Claude Cache",
        "Zweite Frage",
    );
    c2.cache = false;
    c2.code = true;
    let t2 = h_claude.runner.start_turn(c2).await.unwrap();
    Arc::clone(&h_claude.runner).stream_turn(t2).await;

    let saved_cl = h_claude
        .store
        .lock()
        .unwrap()
        .get_job(&cl_session)
        .unwrap()
        .unwrap();
    assert_eq!(saved_cl.cache, Some(false));
    assert_eq!(saved_cl.code, Some(true));
    let est = estimate_run_cost(&PriceBook::built_in(), &saved_cl).unwrap();
    assert_eq!(est.total_usd.round_dp(2).to_string(), "3.75");
}

fn legacy_openai_live_entry() -> JobEntry {
    JobEntry {
        name: "live/legacy-oa".to_string(),
        provider: Provider::OpenAi,
        mode: ExecutionMode::LiveChat,
        label: "Alt".to_string(),
        model: "gpt-6.3-astra".to_string(),
        files: Vec::new(),
        file_paths: Vec::new(),
        prompts: BTreeMap::from([("prompt-1".to_string(), "Alt?".to_string())]),
        system: String::new(),
        think: "Standard".to_string(),
        max_out: 4096,
        cache: None,
        code: None,
        interactions: None,
        description: None,
        created: "2026-12-20T10:00:00".to_string(),
        status: JobStatus::Succeeded,
        provider_state: Some("completed".to_string()),
        api_model: None,
        container_id: None,
        error: None,
        rows: vec![JobRow {
            key: "prompt-1".to_string(),
            prompt: "Alt?".to_string(),
            text: "Alt!".to_string(),
            thinking: None,
            model: "gpt-6.3-astra".to_string(),
            finish: "STOP".to_string(),
            usage: TokenUsage::default(),
            error: None,
            secs: Some(1),
            files: Vec::new(),
            replay_steps: Vec::new(),
        }],
    }
}

#[tokio::test]
async fn runner_persists_provider_flags_retry_and_legacy_compat() {
    let h_gem = make_runner(
        Provider::Gemini,
        vec![
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["G1"],
                usage: TokenUsage::default(),
            },
            FakeStreamBehavior::Complete {
                thinking: Vec::new(),
                text: vec!["G1-retry"],
                usage: TokenUsage::default(),
            },
        ],
    );
    let mut g_req = simple_send_req(
        None,
        Provider::Gemini,
        "gemini-4-carbon",
        "Gem Flags",
        "Plot",
    );
    g_req.cache = true;
    g_req.code = true;
    let gt = h_gem.runner.start_turn(g_req).await.unwrap();
    let gs = gt.session_id.clone();
    Arc::clone(&h_gem.runner).stream_turn(gt).await;
    {
        let reqs = &h_gem.state.lock().unwrap().received_requests;
        assert!(reqs[0].enable_prompt_cache);
        assert!(reqs[0].enable_code_execution);
        assert_eq!(reqs[0].artifact_entry.as_deref(), Some(gs.as_str()));
        assert_eq!(reqs[0].artifact_row_key.as_deref(), Some("prompt-1"));
    }
    let g_saved = h_gem.store.lock().unwrap().get_job(&gs).unwrap().unwrap();
    assert_eq!(g_saved.cache, Some(true));
    assert_eq!(g_saved.code, Some(true));

    let mut g_retry = simple_retry_req(&gs, Provider::Gemini, "gemini-4-carbon");
    g_retry.cache = false;
    g_retry.code = false;
    let grt = h_gem.runner.start_retry_turn(g_retry).await.unwrap();
    Arc::clone(&h_gem.runner).stream_turn(grt).await;
    let g_after = h_gem.store.lock().unwrap().get_job(&gs).unwrap().unwrap();
    assert_eq!(g_after.cache, Some(false));
    assert_eq!(g_after.code, Some(false));

    let h_oa = make_runner(
        Provider::OpenAi,
        vec![FakeStreamBehavior::Complete {
            thinking: Vec::new(),
            text: vec!["OA2"],
            usage: TokenUsage::default(),
        }],
    );
    h_oa.store
        .lock()
        .unwrap()
        .upsert_job(&legacy_openai_live_entry())
        .unwrap();
    let mut oa_req = simple_send_req(
        Some("live/legacy-oa".to_string()),
        Provider::OpenAi,
        "gpt-6.3-astra",
        "Alt",
        "Neu?",
    );
    oa_req.cache = true;
    oa_req.code = true;
    let oat = h_oa.runner.start_turn(oa_req).await.unwrap();
    Arc::clone(&h_oa.runner).stream_turn(oat).await;
    let oa_saved = h_oa
        .store
        .lock()
        .unwrap()
        .get_job("live/legacy-oa")
        .unwrap()
        .unwrap();
    assert_eq!(oa_saved.cache, None);
    assert_eq!(oa_saved.code, None);
    assert_eq!(oa_saved.rows.len(), 2);
}

struct CountingProviderFactory {
    provider: Option<Arc<dyn LiveChatProvider>>,
    calls: Arc<AtomicUsize>,
}

impl LiveChatProviderFactory for CountingProviderFactory {
    fn create_live_chat(
        &self,
        _provider: Provider,
    ) -> Result<Arc<dyn LiveChatProvider>, CoreError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.provider
            .clone()
            .ok_or_else(|| CoreError::Validation("Claude-API-Key fehlt.".to_string()))
    }
}

fn make_claude_retry_runner(
    base_url: Option<String>,
    secret: &str,
    data_dir: &Path,
) -> (
    Arc<LiveChatRunner>,
    Arc<Mutex<JobStore>>,
    Arc<RecordingJobSink>,
    Arc<AtomicUsize>,
) {
    let provider: Option<Arc<dyn LiveChatProvider>> = base_url.map(|url| {
        Arc::new(
            ClaudeLiveChatProvider::with_config(
                secret,
                ClaudeLiveChatConfig {
                    base_url: url,
                    http: HttpClientConfig::quick().without_ipv4_first(),
                    streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
                },
                make_cache(),
                data_dir,
            )
            .unwrap(),
        ) as Arc<dyn LiveChatProvider>
    });
    let calls = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let job_sink = Arc::new(RecordingJobSink::default());
    let runner = Arc::new(LiveChatRunner::new(
        Arc::clone(&store),
        Arc::new(CountingProviderFactory {
            provider,
            calls: Arc::clone(&calls),
        }),
        job_sink.clone(),
        Arc::new(RecordingChatSink::default()),
        ArtifactStore::new(data_dir),
    ));
    (runner, store, job_sink, calls)
}

fn claude_retry_entry(name: &str, provider: Provider, files: Vec<RowFile>) -> JobEntry {
    JobEntry {
        name: name.to_string(),
        provider,
        mode: ExecutionMode::LiveChat,
        label: "Artefakt-Retry".to_string(),
        model: "claude-sonnet-5-5".to_string(),
        files: Vec::new(),
        file_paths: Vec::new(),
        prompts: BTreeMap::from([("prompt-1".to_string(), "Erstelle Datei".to_string())]),
        system: String::new(),
        think: "Standard".to_string(),
        max_out: 4096,
        cache: Some(true),
        code: Some(true),
        interactions: None,
        description: Some("Unverändert".to_string()),
        created: "2026-12-25T10:00:00".to_string(),
        status: JobStatus::Succeeded,
        provider_state: Some("completed".to_string()),
        api_model: None,
        container_id: None,
        error: None,
        rows: vec![JobRow {
            key: "prompt-1".to_string(),
            prompt: "Erstelle Datei".to_string(),
            text: "Antwort bleibt unverändert.".to_string(),
            thinking: Some("Skizze".to_string()),
            model: "claude-sonnet-5-5".to_string(),
            finish: "STOP".to_string(),
            usage: TokenUsage::default(),
            error: None,
            secs: Some(3),
            files,
            replay_steps: Vec::new(),
        }],
    }
}

#[tokio::test]
async fn claude_retry_artifact_download_succeeds_and_preserves_other_data() {
    let secret = "sk-ant-RetrySecret1234567890";
    let svg_bytes = b"<svg><text>retried</text></svg>";
    let (base_url, captured) = spawn_mock_server(vec![
        (
            200,
            "application/json",
            json!({ "id": "f_fail", "filename": "chart.svg", "downloadable": true }).to_string(),
        ),
        (
            200,
            "image/svg+xml",
            String::from_utf8(svg_bytes.to_vec()).unwrap(),
        ),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let artifacts = ArtifactStore::new(dir.path());
    let sibling = artifacts
        .save_artifact("live/cl-retry", "prompt-1", "f_ok", "ok.txt", b"ok")
        .unwrap();
    let (runner, store, job_sink, calls) =
        make_claude_retry_runner(Some(base_url), secret, dir.path());
    let entry = claude_retry_entry(
        "live/cl-retry",
        Provider::Claude,
        vec![
            RowFile {
                id: "f_fail".to_string(),
                name: Some("alt.svg".to_string()),
                path: None,
                size: None,
                error: Some("HTTP 500".to_string()),
            },
            sibling.clone(),
        ],
    );
    store.lock().unwrap().upsert_job(&entry).unwrap();

    let updated = runner
        .retry_artifact_download("live/cl-retry", "prompt-1", "f_fail")
        .await
        .unwrap();
    assert_eq!(updated.id, "f_fail");
    assert_eq!(updated.name.as_deref(), Some("chart.svg"));
    assert_eq!(updated.error, None);
    assert_eq!(updated.size, Some(svg_bytes.len() as u64));
    assert_eq!(
        std::fs::read(artifacts.resolve_artifact_file(&updated).unwrap()).unwrap(),
        svg_bytes
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].request_line, "GET /v1/files/f_fail HTTP/1.1");
    assert!(!reqs[0].headers.contains_key("anthropic-beta"));
    assert_eq!(
        reqs[1].request_line,
        "GET /v1/files/f_fail/content HTTP/1.1"
    );
    assert!(!reqs[1].headers.contains_key("anthropic-beta"));
    drop(reqs);

    let reloaded = store
        .lock()
        .unwrap()
        .get_job("live/cl-retry")
        .unwrap()
        .unwrap();
    assert_eq!(reloaded.rows[0].text, "Antwort bleibt unverändert.");
    assert_eq!(
        reloaded.rows[0].files.iter().find(|f| f.id == "f_fail"),
        Some(&updated)
    );
    assert_eq!(
        reloaded.rows[0].files.iter().find(|f| f.id == "f_ok"),
        Some(&sibling)
    );
    assert!(job_sink.0.lock().unwrap().iter().any(|ev| matches!(
        ev,
        JobEvent::Updated { name, status: JobStatus::Succeeded, .. } if name == "live/cl-retry"
    )));
}

#[tokio::test]
async fn claude_retry_artifact_download_handles_reerrors_and_masks_secrets() {
    let secret = "sk-ant-ReErrorSecret9876543210";
    let (base_url, _) = spawn_mock_server(vec![
        (
            500,
            "application/json",
            json!({ "error": { "type": "api_error", "message": format!("boom {secret}") } })
                .to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "f_content", "filename": "bericht.pdf", "downloadable": true })
                .to_string(),
        ),
        (
            404,
            "application/json",
            json!({ "error": { "type": "not_found_error", "message": format!("gone {secret}") } })
                .to_string(),
        ),
        (
            400,
            "application/json",
            json!({ "error": { "type": "invalid_request_error", "message": format!("no {secret}"), "details": { "error_code": "file_not_downloadable" } } }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "f_not_dl", "filename": "upload.txt", "downloadable": false }).to_string(),
        ),
    ])
    .await;
    let dir = tempfile::tempdir().unwrap();
    let (runner, store, _, _) = make_claude_retry_runner(Some(base_url), secret, dir.path());
    let fail = |id: &str, name: Option<&str>| RowFile {
        id: id.to_string(),
        name: name.map(ToOwned::to_owned),
        path: None,
        size: None,
        error: Some("Vorheriger Fehler".to_string()),
    };
    store
        .lock()
        .unwrap()
        .upsert_job(&claude_retry_entry(
            "live/cl-errs",
            Provider::Claude,
            vec![
                fail("f_meta", Some("alter-name.xlsx")),
                fail("f_content", None),
                fail("f_400", None),
                fail("f_not_dl", None),
            ],
        ))
        .unwrap();

    let r500 = runner
        .retry_artifact_download("live/cl-errs", "prompt-1", "f_meta")
        .await
        .unwrap();
    assert_eq!(r500.name.as_deref(), Some("alter-name.xlsx"));
    let err500 = r500.error.as_deref().unwrap();
    assert!(err500.contains("HTTP 500") && !err500.contains(secret));

    let r404 = runner
        .retry_artifact_download("live/cl-errs", "prompt-1", "f_content")
        .await
        .unwrap();
    assert_eq!(r404.name.as_deref(), Some("bericht.pdf"));
    let err404 = r404.error.as_deref().unwrap();
    assert!(
        err404.contains("HTTP 404") && err404.contains("abgelaufen") && !err404.contains(secret)
    );

    let r400 = runner
        .retry_artifact_download("live/cl-errs", "prompt-1", "f_400")
        .await
        .unwrap();
    let err400 = r400.error.as_deref().unwrap();
    assert!(
        err400.contains("HTTP 400")
            && err400.contains("nicht zum Herunterladen")
            && !err400.contains(secret)
    );

    let r_not_dl = runner
        .retry_artifact_download("live/cl-errs", "prompt-1", "f_not_dl")
        .await
        .unwrap();
    let err_not_dl = r_not_dl.error.as_deref().unwrap();
    assert!(err_not_dl.contains("HTTP 400") && err_not_dl.contains("nicht zum Herunterladen"));
}

async fn assert_retry_validation_errors(runner: &LiveChatRunner, calls: &AtomicUsize) {
    for (job, row, file) in [
        (" ", "prompt-1", "f_ok"),
        ("live/cache", "", "f_ok"),
        ("live/cache", "prompt-1", " "),
        ("live/fehlt", "prompt-1", "f_ok"),
        ("live/cache", "prompt-9", "f_ok"),
        ("live/cache", "prompt-1", "f_x"),
    ] {
        assert!(
            runner
                .retry_artifact_download(job, row, file)
                .await
                .is_err()
        );
    }
    let gem_err = runner
        .retry_artifact_download("live/gemini", "prompt-1", "g_1")
        .await
        .unwrap_err()
        .to_string();
    assert!(gem_err.contains("Claude"));
    let key_err = runner
        .retry_artifact_download("live/cache", "prompt-1", "f_missing_key")
        .await
        .unwrap_err()
        .to_string();
    assert!(key_err.contains("API-Key"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn claude_retry_artifact_download_uses_local_cache_and_validates_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = ArtifactStore::new(dir.path());
    let saved_ok = artifacts
        .save_artifact("live/cache", "prompt-1", "f_ok", "da.png", b"PNG")
        .unwrap();
    let saved_stale = artifacts
        .save_artifact("live/cache", "prompt-1", "f_stale", "stale.pdf", b"%PDF")
        .unwrap();

    // Kein Provider / API-Key nötig bei Cache-Hit!
    let (runner, store, _, calls) = make_claude_retry_runner(None, "unused", dir.path());
    store
        .lock()
        .unwrap()
        .upsert_job(&claude_retry_entry(
            "live/cache",
            Provider::Claude,
            vec![
                saved_ok.clone(),
                RowFile {
                    id: "f_stale".to_string(),
                    name: Some("stale.pdf".to_string()),
                    path: None,
                    size: None,
                    error: Some("Veralteter Fehler".to_string()),
                },
                RowFile {
                    id: "f_missing_key".to_string(),
                    name: None,
                    path: None,
                    size: None,
                    error: Some("HTTP 500".to_string()),
                },
            ],
        ))
        .unwrap();
    store
        .lock()
        .unwrap()
        .upsert_job(&claude_retry_entry(
            "live/gemini",
            Provider::Gemini,
            vec![RowFile {
                id: "g_1".to_string(),
                name: None,
                path: None,
                size: None,
                error: Some("Fehler".to_string()),
            }],
        ))
        .unwrap();

    assert_eq!(
        runner
            .retry_artifact_download("live/cache", "prompt-1", "f_ok")
            .await
            .unwrap(),
        saved_ok
    );
    assert_eq!(
        runner
            .retry_artifact_download("live/cache", "prompt-1", "f_stale")
            .await
            .unwrap(),
        saved_stale
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let healed = store
        .lock()
        .unwrap()
        .get_job("live/cache")
        .unwrap()
        .unwrap();
    assert_eq!(
        healed.rows[0].files.iter().find(|f| f.id == "f_stale"),
        Some(&saved_stale)
    );

    assert_retry_validation_errors(&runner, &calls).await;
}

#[tokio::test]
async fn claude_retry_artifact_download_rejects_active_stream() {
    let h = make_runner(
        Provider::Claude,
        vec![FakeStreamBehavior::HangAfterPartial {
            thinking: Vec::new(),
            text: vec!["Läuft"],
            dropped: Arc::new(AtomicBool::new(false)),
            sent_partial: Arc::new(tokio::sync::Notify::new()),
        }],
    );
    let task = h
        .runner
        .start_turn(simple_send_req(
            None,
            Provider::Claude,
            "claude-sonnet-5-5",
            "Aktiv",
            "Warte",
        ))
        .await
        .unwrap();
    let session_id = task.session_id.clone();
    let err = h
        .runner
        .retry_artifact_download(&session_id, "prompt-1", "f_1")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("läuft bereits"));
}

fn claude_ga_cache_mock_responses(
    soon_expires: &str,
    secret: &str,
) -> Vec<(u16, &'static str, String)> {
    vec![
        (
            200,
            "application/json",
            json!({
                "id": "file_ga_1",
                "filename": "probe-a.pdf",
                "expires_at": "2099-01-01T00:00:00Z",
                "downloadable": false,
                "size_bytes": 11
            })
            .to_string(),
        ),
        (
            200,
            "application/json",
            json!({
                "id": "file_ga_1",
                "expires_at": "2099-01-01T00:00:00Z",
                "downloadable": false,
                "size_bytes": 11
            })
            .to_string(),
        ),
        (
            200,
            "application/json",
            json!({
                "id": "file_ga_null",
                "filename": "null-ttl.pdf",
                "expires_at": null,
                "downloadable": false,
                "size_bytes": 12
            })
            .to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_ga_null", "expires_at": null }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_ga_1", "expires_at": "2020-01-01T00:00:00Z" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_ga_2", "expires_at": "2099-01-01T00:00:00Z" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_ga_2", "expires_at": soon_expires }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_ga_3", "expires_at": "2099-01-01T00:00:00Z" }).to_string(),
        ),
        (
            404,
            "application/json",
            json!({
                "type": "error",
                "error": {
                    "type": "not_found_error",
                    "message": format!("The file's expires_at has passed {secret}"),
                    "details": { "error_code": "file_expired" }
                }
            })
            .to_string(),
        ),
    ]
}

#[tokio::test]
async fn claude_ga_file_cache_verifies_remote_expiry_and_handles_null_expires_at() {
    let secret = "sk-ant-GaCacheSecret1234567890";
    let soon_expires = Timestamp::now()
        .checked_add(SignedDuration::from_mins(2))
        .unwrap()
        .to_string();
    let (base_url, captured) =
        spawn_mock_server(claude_ga_cache_mock_responses(&soon_expires, secret)).await;

    let cache = make_cache();
    let dir = tempfile::tempdir().unwrap();
    let provider = ClaudeLiveChatProvider::with_config(
        secret,
        ClaudeLiveChatConfig {
            base_url,
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
        },
        cache.clone(),
        dir.path(),
    )
    .unwrap();

    // Fall 1: Zukunftiges expires_at -> Cache-Hit
    let f1 = provider
        .upload_file("probe-a.pdf", b"%PDF-ga-111", "application/pdf")
        .await
        .unwrap();
    assert_eq!(f1.id, "file_ga_1");
    let f1_hit = provider
        .upload_file("probe-a-copy.pdf", b"%PDF-ga-111", "application/pdf")
        .await
        .unwrap();
    assert_eq!(f1_hit.id, "file_ga_1");

    // Fall 2: GA expires_at=null -> lokaler 72h-Fallback + Cache-Hit bei null
    let f_null = provider
        .upload_file("null-ttl.pdf", b"%PDF-ga-null", "application/pdf")
        .await
        .unwrap();
    assert_eq!(f_null.id, "file_ga_null");
    let cached_null = cache
        .get_cached_file(Provider::Claude, &f_null.sha256)
        .unwrap()
        .unwrap();
    assert!(cached_null.expires_at.is_some());
    let f_null_hit = provider
        .upload_file("null-ttl-copy.pdf", b"%PDF-ga-null", "application/pdf")
        .await
        .unwrap();
    assert_eq!(f_null_hit.id, "file_ga_null");

    // Fall 3: Remote HTTP 200 mit abgelaufenem expires_at (GA-30-Tage-Karenzzeit) -> Re-Upload
    let f2 = provider
        .upload_file("probe-a.pdf", b"%PDF-ga-111", "application/pdf")
        .await
        .unwrap();
    assert_eq!(f2.id, "file_ga_2");

    // Fall 4: Remote expires_at < 5 Min Restlaufzeit -> Re-Upload
    let f3 = provider
        .upload_file("probe-a.pdf", b"%PDF-ga-111", "application/pdf")
        .await
        .unwrap();
    assert_eq!(f3.id, "file_ga_3");

    // Fall 5: GA 404 file_expired beim Artefakt-Download -> deutsche Fehlermeldung ohne Secret
    let expired_file = provider
        .download_generated_file("live/ga", "prompt-1", "file_expired_1")
        .await;
    let err = expired_file.error.as_deref().unwrap();
    assert!(
        err.contains("HTTP 404") && err.contains("abgelaufen") && !err.contains(secret),
        "Unerwartete Fehlermeldung: {err}"
    );

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 9);
    for (idx, req) in reqs.iter().enumerate() {
        assert!(
            !req.headers.contains_key("anthropic-beta"),
            "Request #{idx} ({}) durfte keinen anthropic-beta-Header senden",
            req.request_line
        );
    }
}

fn claude_20260521_mock_responses() -> Vec<(u16, &'static str, String)> {
    let sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":40}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Start.\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_ed\",\"name\":\"text_editor_code_execution\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"text_editor_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_ed\",\"content\":{\"type\":\"text_editor_code_execution_view_result\",\"file_type\":\"text\",\"content\":\"print(1)\",\"num_lines\":1,\"start_line\":1,\"total_lines\":1}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"text_editor_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_ed2\",\"content\":{\"type\":\"text_editor_code_execution_create_result\",\"is_file_update\":false}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_sh\",\"name\":\"bash_code_execution\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_sh\",\"content\":{\"type\":\"bash_code_execution_result\",\"stdout\":\"ok\",\"stderr\":\"\",\"return_code\":0,\"content\":[{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_bash_1\"}]}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"content_block\":{\"type\":\"code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_enc\",\"content\":{\"type\":\"encrypted_code_execution_result\",\"encrypted_stdout\":\"abc\",\"return_code\":0,\"content\":[{\"type\":\"code_execution_output\",\"file_id\":\"file_bash_1\"},{\"type\":\"code_execution_output\",\"file_id\":\"file_enc_2\"}]}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Ende.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":12}}\n\n",
    );
    vec![
        (200, "text/event-stream", sse.to_string()),
        (
            200,
            "application/json",
            json!({ "id": "file_bash_1", "filename": "chart.png", "downloadable": true })
                .to_string(),
        ),
        (200, "image/png", "PNG1".to_string()),
        (
            200,
            "application/json",
            json!({ "id": "file_enc_2", "filename": "summary.txt", "downloadable": true })
                .to_string(),
        ),
        (200, "text/plain", "ok".to_string()),
    ]
}

#[tokio::test]
async fn claude_code_execution_20260521_handles_text_editor_encrypted_results_and_preserves_system_prompt()
 {
    let (base_url, captured) = spawn_mock_server(claude_20260521_mock_responses()).await;
    let dir = tempfile::tempdir().unwrap();
    let provider = ClaudeLiveChatProvider::with_config(
        "sk-ant-TestKey20260521",
        ClaudeLiveChatConfig {
            base_url,
            http: HttpClientConfig::quick().without_ipv4_first(),
            streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
        },
        make_cache(),
        dir.path(),
    )
    .unwrap();

    let system = "Unveränderte Systemanweisung.";
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "claude-haiku-5-5".to_string(),
                system: system.to_string(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Erzeuge Dateien.".to_string(),
                    replay_steps: Vec::new(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
                enable_prompt_cache: true,
                enable_code_execution: true,
                artifact_entry: Some("live/cl-20260521".to_string()),
                artifact_row_key: Some("prompt-1".to_string()),
                container_id: None,
            },
            tx,
        )
        .await
        .unwrap();

    let (progress_steps, row) = collect_progress_and_completed(&mut rx);
    assert_eq!(progress_steps, 2);
    assert_eq!(row.text, "Start.\n\nEnde.");
    assert!(row.error.is_none());
    assert_eq!(row.files.len(), 2);
    assert_eq!(row.files[0].id, "file_bash_1");
    assert_eq!(row.files[0].name.as_deref(), Some("chart.png"));
    assert_eq!(row.files[1].id, "file_enc_2");
    assert_eq!(row.files[1].name.as_deref(), Some("summary.txt"));

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 5);
    let body: Value = serde_json::from_str(&reqs[0].body).unwrap();
    assert_eq!(body["system"], system);
    assert_eq!(
        body["tools"],
        json!([{ "type": "code_execution_20260521", "name": "code_execution" }])
    );
    for req in reqs.iter() {
        assert!(!req.headers.contains_key("anthropic-beta"));
    }
}

struct FixedLiveChatFactory(Arc<dyn LiveChatProvider>);

impl LiveChatProviderFactory for FixedLiveChatFactory {
    fn create_live_chat(
        &self,
        _provider: Provider,
    ) -> Result<Arc<dyn LiveChatProvider>, CoreError> {
        Ok(Arc::clone(&self.0))
    }
}

fn make_claude_mock_provider(
    api_key: &str,
    base_url: String,
    data_dir: &Path,
) -> Arc<ClaudeLiveChatProvider> {
    Arc::new(
        ClaudeLiveChatProvider::with_config(
            api_key,
            ClaudeLiveChatConfig {
                base_url,
                http: HttpClientConfig::quick().without_ipv4_first(),
                streaming_http: HttpClientConfig::streaming().without_ipv4_first(),
            },
            make_cache(),
            data_dir,
        )
        .unwrap(),
    )
}

fn make_runner_with_provider(
    provider: Arc<dyn LiveChatProvider>,
    data_dir: &Path,
) -> (Arc<LiveChatRunner>, Arc<Mutex<JobStore>>) {
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let runner = Arc::new(LiveChatRunner::new(
        Arc::clone(&store),
        Arc::new(FixedLiveChatFactory(provider)),
        Arc::new(RecordingJobSink::default()),
        Arc::new(RecordingChatSink::default()),
        ArtifactStore::new(data_dir),
    ));
    (runner, store)
}

fn simple_claude_req(session_id: Option<String>, code: bool, prompt: &str) -> SendLiveChatRequest {
    SendLiveChatRequest {
        session_id,
        provider: Provider::Claude,
        model: "claude-haiku-5-5".to_string(),
        label: "Container-Test".to_string(),
        system: "Kurz antworten.".to_string(),
        file_paths: Vec::new(),
        think: "low".to_string(),
        max_out: 4096,
        cache: false,
        code,
        seed_turns: Vec::new(),
        prompt: prompt.to_string(),
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    }
}

fn collect_all_stream_events(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<LiveChatStreamEvent>,
) -> Vec<LiveChatStreamEvent> {
    let mut out = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        out.push(ev);
    }
    out
}

fn claude_container_reuse_mock_responses() -> Vec<(u16, &'static str, String)> {
    let turn_1_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":20}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"In /tmp abgelegt.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"cntr_sess_1\",\"expires_at\":\"2026-12-25T19:00:00Z\"}},\"usage\":{\"output_tokens\":8}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );
    let turn_2_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":30}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_1\",\"content\":{\"type\":\"bash_code_execution_result\",\"stdout\":\"\",\"stderr\":\"\",\"return_code\":0,\"content\":[{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_rescued_1\"}]}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Nach OUTPUT_DIR kopiert.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"cntr_sess_1\",\"expires_at\":\"2026-12-25T19:05:00Z\"}},\"usage\":{\"output_tokens\":10}}\n\n",
    );
    let turn_3_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":40}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Ohne Sandbox.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":6}}\n\n",
    );
    let retry_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"container\":{\"id\":\"cntr_from_start\",\"expires_at\":\"2026-12-25T19:10:00Z\"},\"usage\":{\"input_tokens\":42}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Retry OK.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n",
    );
    vec![
        (200, "text/event-stream", turn_1_sse.to_string()),
        (200, "text/event-stream", turn_2_sse.to_string()),
        (
            200,
            "application/json",
            json!({ "id": "file_rescued_1", "filename": "rescued.txt" }).to_string(),
        ),
        (200, "text/plain", "hallo-aus-tmp".to_string()),
        (200, "text/event-stream", turn_3_sse.to_string()),
        (200, "text/event-stream", retry_sse.to_string()),
    ]
}

fn load_job(store: &Mutex<JobStore>, session_id: &str) -> JobEntry {
    store.lock().unwrap().get_job(session_id).unwrap().unwrap()
}

#[tokio::test]
async fn claude_runner_persists_reuses_container_id_and_omits_when_code_disabled() {
    let (base_url, captured) = spawn_mock_server(claude_container_reuse_mock_responses()).await;
    let dir = tempfile::tempdir().unwrap();
    let provider = make_claude_mock_provider("sk-ant-secret-123456", base_url, dir.path());
    let (runner, store) = make_runner_with_provider(provider, dir.path());

    // Runde 1: noch kein container, Antwort setzt cntr_sess_1
    let t1 = runner
        .start_turn(simple_claude_req(None, true, "Erzeuge /tmp/rescued.txt"))
        .await
        .unwrap();
    let session_id = t1.session_id.clone();
    Arc::clone(&runner).stream_turn(t1).await;
    assert_eq!(
        load_job(&store, &session_id).container_id.as_deref(),
        Some("cntr_sess_1")
    );

    // Runde 2: sendet cntr_sess_1 mit und rettet Datei aus $OUTPUT_DIR
    let t2 = runner
        .start_turn(simple_claude_req(
            Some(session_id.clone()),
            true,
            "Kopiere nach $OUTPUT_DIR",
        ))
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t2).await;
    let after_t2 = load_job(&store, &session_id);
    assert_eq!(
        after_t2.rows[1].files[0].name.as_deref(),
        Some("rescued.txt")
    );
    assert_eq!(after_t2.rows[1].files[0].error, None);

    // Runde 3: code=false lässt tools & container weg, behält aber container_id in SQLite
    let t3 = runner
        .start_turn(simple_claude_req(
            Some(session_id.clone()),
            false,
            "Nur Text",
        ))
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t3).await;
    assert_eq!(
        load_job(&store, &session_id).container_id.as_deref(),
        Some("cntr_sess_1")
    );

    // Retry mit code=true sendet erneut cntr_sess_1 und übernimmt container.id aus message_start
    let t_retry = runner
        .start_retry_turn(RetryLiveChatRequest {
            session_id: session_id.clone(),
            provider: Provider::Claude,
            model: "claude-haiku-5-5".to_string(),
            system: "Kurz antworten.".to_string(),
            file_paths: Vec::new(),
            think: "low".to_string(),
            max_out: 4096,
            cache: false,
            code: true,
        })
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t_retry).await;
    assert_eq!(
        load_job(&store, &session_id).container_id.as_deref(),
        Some("cntr_from_start")
    );

    let reqs = captured.lock().unwrap();
    let b1: Value = serde_json::from_str(&reqs[0].body).unwrap();
    let b2: Value = serde_json::from_str(&reqs[1].body).unwrap();
    let b3: Value = serde_json::from_str(&reqs[4].body).unwrap();
    let b_retry: Value = serde_json::from_str(&reqs[5].body).unwrap();
    assert!(b1.get("container").is_none());
    assert_eq!(b2["container"], "cntr_sess_1");
    assert!(b3.get("tools").is_none());
    assert!(b3.get("container").is_none());
    assert_eq!(b_retry["container"], "cntr_sess_1");
}

fn claude_expired_container_mock_responses(secret: &str) -> Vec<(u16, &'static str, String)> {
    let fresh_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":15}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Neuer Container läuft.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"cntr_fresh_2\",\"expires_at\":\"2026-12-25T20:00:00Z\"}},\"usage\":{\"output_tokens\":7}}\n\n",
    );
    vec![
        (
            400,
            "application/json",
            json!({
                "type": "error",
                "error": {
                    "type": "invalid_request_error",
                    "message": format!("Container cntr_old_1 has expired ({secret})")
                }
            })
            .to_string(),
        ),
        (200, "text/event-stream", fresh_sse.to_string()),
        (
            404,
            "application/json",
            json!({
                "type": "error",
                "error": { "type": "not_found_error", "message": "Container cntr_fresh_2 not found" }
            })
            .to_string(),
        ),
        (
            500,
            "application/json",
            json!({
                "type": "error",
                "error": { "type": "api_error", "message": format!("Serverfehler {secret}") }
            })
            .to_string(),
        ),
        (
            404,
            "application/json",
            json!({
                "type": "error",
                "error": { "type": "not_found_error", "message": "model: unknown-model not found" }
            })
            .to_string(),
        ),
    ]
}

#[tokio::test]
async fn claude_expired_container_resets_retries_once_and_persists_reset_on_failure() {
    let secret = "sk-ant-expired-secret-99999";
    let (base_url, captured) =
        spawn_mock_server(claude_expired_container_mock_responses(secret)).await;
    let dir = tempfile::tempdir().unwrap();
    let provider = make_claude_mock_provider(secret, base_url, dir.path());
    let (runner, store) = make_runner_with_provider(Arc::clone(&provider) as _, dir.path());

    let mut seed_entry = claude_retry_entry("live/expired-1", Provider::Claude, Vec::new());
    seed_entry.container_id = Some("cntr_old_1".to_string());
    seed_entry.code = Some(true);
    store.lock().unwrap().upsert_job(&seed_entry).unwrap();

    // Fall 1: HTTP 400 expired -> Reset, Retry ohne container, neue ID cntr_fresh_2 gespeichert
    let t1 = runner
        .start_turn(simple_claude_req(
            Some("live/expired-1".to_string()),
            true,
            "Weiterarbeiten",
        ))
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t1).await;
    let after_ok = load_job(&store, "live/expired-1");
    assert_eq!(after_ok.status, JobStatus::Succeeded);
    assert_eq!(after_ok.container_id.as_deref(), Some("cntr_fresh_2"));
    assert_eq!(after_ok.rows[1].text, "Neuer Container läuft.");
    assert!(!serde_json::to_string(&after_ok).unwrap().contains(secret));

    // Fall 2: HTTP 404 container not found -> Reset, Retry schlägt mit 500 fehl -> container_id bleibt None
    let t2 = runner
        .start_turn(simple_claude_req(
            Some("live/expired-1".to_string()),
            true,
            "Noch eine Frage",
        ))
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t2).await;
    let after_fail = load_job(&store, "live/expired-1");
    assert_eq!(after_fail.status, JobStatus::Failed);
    assert_eq!(after_fail.container_id, None);
    assert!(!serde_json::to_string(&after_fail).unwrap().contains(secret));

    // Fall 3: Unverwandter 404 (kein Container erwähnt) -> kein Retry, kein ContainerUpdated(None)
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let err = provider
        .send_message_stream(
            LiveChatRequest {
                model: "unknown-model".to_string(),
                system: String::new(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Test".to_string(),
                    replay_steps: Vec::new(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
                enable_prompt_cache: false,
                enable_code_execution: true,
                artifact_entry: None,
                artifact_row_key: None,
                container_id: Some("cntr_keep".to_string()),
            },
            tx,
        )
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("HTTP 404") && err.contains("unknown-model"));
    let evs = collect_all_stream_events(&mut rx);
    assert!(!evs.iter().any(|ev| matches!(
        ev,
        LiveChatStreamEvent::ContainerUpdated { container_id: None }
    )));

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 5);
    let r1_body: Value = serde_json::from_str(&reqs[0].body).unwrap();
    let r2_body: Value = serde_json::from_str(&reqs[1].body).unwrap();
    assert_eq!(r1_body["container"], "cntr_old_1");
    assert!(r2_body.get("container").is_none());
    assert_eq!(r2_body["messages"], r1_body["messages"]);
}

fn claude_pause_turn_mock_responses() -> Vec<(u16, &'static str, String)> {
    let seg_1 = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5-5\",\"usage\":{\"input_tokens\":100,\"cache_read_input_tokens\":20,\"cache_creation_input_tokens\":10,\"cache_creation\":{\"ephemeral_5m_input_tokens\":4,\"ephemeral_1h_input_tokens\":6}}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Schritt 1.\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig_part_1\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"_part_2\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Zwischenstand.\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_p1\",\"name\":\"bash_code_execution\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"command\\\":\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"\\\"python step1.py\\\"}\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":3,\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_p1\",\"content\":{\"type\":\"bash_code_execution_result\",\"stdout\":\"ok\",\"stderr\":\"\",\"return_code\":0,\"content\":[{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_p1\"}]}}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":3}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"pause_turn\",\"container\":{\"id\":\"cntr_p1\",\"expires_at\":\"2026-12-25T20:00:00Z\"}},\"usage\":{\"output_tokens\":50,\"output_tokens_details\":{\"thinking_tokens\":15},\"server_tool_use\":{\"code_execution_requests\":1}}}\n\n",
    );
    let seg_2 = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5-5\",\"usage\":{\"input_tokens\":120,\"cache_read_input_tokens\":50,\"cache_creation_input_tokens\":0,\"cache_creation\":{\"ephemeral_5m_input_tokens\":0,\"ephemeral_1h_input_tokens\":0}}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_p2\",\"content\":{\"type\":\"bash_code_execution_result\",\"stdout\":\"done\",\"stderr\":\"\",\"return_code\":0,\"content\":[{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_p1\"},{\"type\":\"bash_code_execution_output\",\"file_id\":\"file_p2\"}]}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Endergebnis.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"cntr_p1\",\"expires_at\":\"2026-12-25T20:05:00Z\"}},\"usage\":{\"output_tokens\":30,\"output_tokens_details\":{\"thinking_tokens\":5},\"server_tool_use\":{\"code_execution_requests\":1}}}\n\n",
    );
    vec![
        (200, "text/event-stream", seg_1.to_string()),
        (200, "text/event-stream", seg_2.to_string()),
        (
            200,
            "application/json",
            json!({ "id": "file_p1", "filename": "part1.txt" }).to_string(),
        ),
        (200, "text/plain", "eins".to_string()),
        (
            200,
            "application/json",
            json!({ "id": "file_p2", "filename": "part2.txt" }).to_string(),
        ),
        (200, "text/plain", "zwei".to_string()),
    ]
}

fn assert_pause_turn_continuation_request(req_body: &str) {
    let cont_body: Value = serde_json::from_str(req_body).unwrap();
    assert_eq!(cont_body["container"], "cntr_p1");
    let msgs = cont_body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2); // nur user + assistant, keine künstliche user-Nachricht
    assert_eq!(msgs[1]["role"], "assistant");
    let blocks = msgs[1]["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 4);
    assert_eq!(blocks[0]["type"], "thinking");
    assert_eq!(blocks[0]["thinking"], "Schritt 1.");
    assert_eq!(blocks[0]["signature"], "sig_part_1_part_2");
    assert_eq!(blocks[1]["type"], "text");
    assert_eq!(blocks[1]["text"], "Zwischenstand.");
    assert_eq!(blocks[2]["type"], "server_tool_use");
    assert_eq!(blocks[2]["input"], json!({ "command": "python step1.py" }));
    assert_eq!(blocks[3]["type"], "bash_code_execution_tool_result");
}

#[tokio::test]
async fn claude_pause_turn_auto_continues_replays_exact_blocks_and_sums_usage() {
    let (base_url, captured) = spawn_mock_server(claude_pause_turn_mock_responses()).await;
    let dir = tempfile::tempdir().unwrap();
    let provider = make_claude_mock_provider("sk-ant-pause-key", base_url, dir.path());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "claude-sonnet-5-5".to_string(),
                system: "System".to_string(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Lange Analyse".to_string(),
                    replay_steps: Vec::new(),
                }],
                thinking_effort: Some("low".to_string()),
                max_output_tokens: 4096,
                enable_prompt_cache: false,
                enable_code_execution: true,
                artifact_entry: Some("live/pause-1".to_string()),
                artifact_row_key: Some("prompt-1".to_string()),
                container_id: None,
            },
            tx,
        )
        .await
        .unwrap();

    let evs = collect_all_stream_events(&mut rx);
    assert!(evs.iter().any(
        |ev| matches!(ev, LiveChatStreamEvent::Progress { step } if step.contains("fort (1/4)"))
    ));
    let Some(LiveChatStreamEvent::Completed { row }) = evs.last() else {
        panic!("Completed fehlt");
    };
    assert_eq!(row.finish, "STOP");
    assert!(row.error.is_none());
    assert_eq!(row.text, "Zwischenstand.\n\nEndergebnis.");
    assert_eq!(row.thinking.as_deref(), Some("Schritt 1."));
    assert_eq!(row.files.len(), 2);
    assert_eq!(row.files[0].id, "file_p1");
    assert_eq!(row.files[1].id, "file_p2");
    assert_eq!(row.usage.input, 300); // (100+120) + (20+50) + 10
    assert_eq!(row.usage.cached, 70);
    assert_eq!(row.usage.thinking, 20);
    assert_eq!(row.usage.output, 60); // (50+30) - 20
    assert_eq!(row.usage.raw["pause_turn_continuations"], 1);
    assert_eq!(
        row.usage.raw["server_tool_use"]["code_execution_requests"],
        2
    );

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 6);
    assert_pause_turn_continuation_request(&reqs[1].body);
}

#[tokio::test]
async fn claude_pause_turn_cap_finishes_cleanly_and_keeps_container_id() {
    let pause_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":10}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Teil.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"pause_turn\",\"container\":{\"id\":\"cntr_cap\",\"expires_at\":\"2026-12-25T21:00:00Z\"}},\"usage\":{\"output_tokens\":2}}\n\n",
    );
    let total_attempts = CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS + 1;
    let responses = (0..total_attempts)
        .map(|_| (200, "text/event-stream", pause_sse.to_string()))
        .collect();
    let (base_url, captured) = spawn_mock_server(responses).await;

    let dir = tempfile::tempdir().unwrap();
    let provider = make_claude_mock_provider("sk-ant-cap-key", base_url, dir.path());
    let (runner, store) = make_runner_with_provider(provider, dir.path());
    let task = runner
        .start_turn(simple_claude_req(None, true, "Sehr lange Schleife"))
        .await
        .unwrap();
    let session_id = task.session_id.clone();
    Arc::clone(&runner).stream_turn(task).await;

    assert_eq!(captured.lock().unwrap().len(), total_attempts);
    let entry = load_job(&store, &session_id);
    assert_eq!(entry.status, JobStatus::Succeeded);
    assert_eq!(entry.container_id.as_deref(), Some("cntr_cap"));
    assert_eq!(entry.rows[0].finish, "PAUSE_TURN");
    assert!(entry.rows[0].error.is_none());
    assert_eq!(
        entry.rows[0].usage.raw["pause_turn_continuations"],
        CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS
    );
    assert_eq!(entry.rows[0].usage.input, 10 * total_attempts as u64);
    assert_eq!(entry.rows[0].usage.output, 2 * total_attempts as u64);
}

fn claude_unavailable_mock_responses() -> Vec<(u16, &'static str, String)> {
    let unavailable_no_output = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":10}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"server_tool_use\",\"id\":\"srvtoolu_1\",\"name\":\"bash_code_execution\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_1\",\"content\":{\"type\":\"bash_code_execution_tool_result_error\",\"error_code\":\"unavailable\"}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Entschuldigung, Tool nicht verfügbar.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"container_01dead\",\"expires_at\":\"2026-12-25T19:00:00Z\"}},\"usage\":{\"output_tokens\":8}}\n\n",
    );
    let fresh_ok = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":12}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"CONTAINER_OK\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"container_01fresh\",\"expires_at\":\"2026-12-25T19:05:00Z\"}},\"usage\":{\"output_tokens\":4}}\n\n",
    );
    let unavailable_after_intro = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":10}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Ich prüfe das.\"}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"bash_code_execution_tool_result\",\"tool_use_id\":\"srvtoolu_2\",\"content\":{\"type\":\"bash_code_execution_tool_result_error\",\"error_code\":\"unavailable\"}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Tool nicht verfügbar.\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"container_01fresh\",\"expires_at\":\"2026-12-25T19:10:00Z\"}},\"usage\":{\"output_tokens\":9}}\n\n",
    );
    vec![
        (200, "text/event-stream", unavailable_no_output.to_string()),
        (200, "text/event-stream", fresh_ok.to_string()),
        (
            200,
            "text/event-stream",
            unavailable_after_intro.to_string(),
        ),
        (200, "text/event-stream", unavailable_no_output.to_string()),
    ]
}

#[tokio::test]
async fn claude_http_200_unavailable_container_resets_retries_or_clears_echoed_dead_id() {
    let (base_url, captured) = spawn_mock_server(claude_unavailable_mock_responses()).await;
    let dir = tempfile::tempdir().unwrap();
    let provider = make_claude_mock_provider("sk-ant-unavail-key", base_url, dir.path());
    let (runner, store) = make_runner_with_provider(Arc::clone(&provider) as _, dir.path());

    let mut seed = claude_retry_entry("live/unavail-1", Provider::Claude, Vec::new());
    seed.container_id = Some("container_01dead".to_string());
    seed.code = Some(true);
    store.lock().unwrap().upsert_job(&seed).unwrap();

    // Fall 1: unavailable vor Output -> Sofort-Abbruch, Retry ohne container, neue ID gespeichert
    let t1 = runner
        .start_turn(simple_claude_req(
            Some("live/unavail-1".to_string()),
            true,
            "echo CONTAINER_OK",
        ))
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t1).await;
    let after_t1 = load_job(&store, "live/unavail-1");
    assert_eq!(after_t1.rows[1].text, "CONTAINER_OK");
    assert!(!after_t1.rows[1].text.contains("Entschuldigung"));
    assert_eq!(after_t1.container_id.as_deref(), Some("container_01fresh"));

    // Fall 2: Intro-Text vor unavailable -> kein Retry, aber container_id trotz Echo auf None
    let t2 = runner
        .start_turn(simple_claude_req(
            Some("live/unavail-1".to_string()),
            true,
            "Noch ein Befehl",
        ))
        .await
        .unwrap();
    Arc::clone(&runner).stream_turn(t2).await;
    let after_t2 = load_job(&store, "live/unavail-1");
    assert!(after_t2.rows[2].text.contains("Ich prüfe das."));
    assert!(after_t2.rows[2].text.contains("Tool nicht verfügbar."));
    assert_eq!(after_t2.container_id, None);

    // Fall 3: Frischer Container (ohne container_id) mit unavailable -> kein Retry
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    provider
        .send_message_stream(
            LiveChatRequest {
                model: "claude-haiku-5-5".to_string(),
                system: String::new(),
                files: Vec::new(),
                messages: vec![LiveChatMessage {
                    role: LiveChatRole::User,
                    text: "Test".to_string(),
                    replay_steps: Vec::new(),
                }],
                thinking_effort: None,
                max_output_tokens: 1024,
                enable_prompt_cache: false,
                enable_code_execution: true,
                artifact_entry: None,
                artifact_row_key: None,
                container_id: None,
            },
            tx,
        )
        .await
        .unwrap();
    let evs = collect_all_stream_events(&mut rx);
    assert!(!evs.iter().any(|ev| matches!(
        ev,
        LiveChatStreamEvent::ContainerUpdated { container_id: None }
    )));

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 4);
    let b1: Value = serde_json::from_str(&reqs[0].body).unwrap();
    let b2: Value = serde_json::from_str(&reqs[1].body).unwrap();
    assert_eq!(b1["container"], "container_01dead");
    assert!(b2.get("container").is_none());
}

fn claude_container_upload_mock_responses() -> Vec<(u16, &'static str, String)> {
    let ok_sse = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5-5\",\"usage\":{\"input_tokens\":40}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"OK\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"container\":{\"id\":\"cntr_cu_1\",\"expires_at\":\"2026-12-25T21:00:00Z\"}},\"usage\":{\"output_tokens\":2}}\n\n",
    );
    vec![
        (
            200,
            "application/json",
            json!({ "id": "file_pdf" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_csv" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_json" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_xlsx" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_xls" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_docx" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_pptx" }).to_string(),
        ),
        (
            200,
            "application/json",
            json!({ "id": "file_png" }).to_string(),
        ),
        (200, "text/event-stream", ok_sse.to_string()),
        (200, "text/event-stream", ok_sse.to_string()),
        (200, "text/event-stream", ok_sse.to_string()),
    ]
}

fn assert_multipart_mime(req: &CapturedRequest, expected_name: &str, expected_mime: &str) {
    assert!(
        req.body.contains(&format!("filename=\"{expected_name}\"")),
        "Erwarteter Dateiname {expected_name} fehlt in:\n{}",
        req.body
    );
    assert!(
        req.body
            .contains(&format!("Content-Type: {expected_mime}\r\n")),
        "Erwarteter MIME-Typ {expected_mime} für {expected_name} fehlt in:\n{}",
        req.body
    );
}

async fn upload_container_test_files(provider: &ClaudeLiveChatProvider) -> Vec<UploadedFile> {
    let specs: &[(&str, &[u8], &str)] = &[
        ("bericht.pdf", b"%PDF-cu", "application/pdf"),
        ("daten.csv", b"a,b\n1,2", "text/csv"),
        ("daten.json", b"{\"k\":1}", "text/plain"),
        ("umsatz.xlsx", b"PK-xlsx", "application/octet-stream"),
        ("alt.xls", b"XLS", "application/octet-stream"),
        ("bericht.docx", b"PK-docx", "application/octet-stream"),
        ("folien.pptx", b"PK-pptx", "application/octet-stream"),
        ("bild.png", b"\x89PNG-cu", "image/png"),
    ];
    let mut out = Vec::with_capacity(specs.len());
    for (name, bytes, mime) in specs {
        out.push(provider.upload_file(name, bytes, mime).await.unwrap());
    }
    out
}

fn make_cu_request(
    files: Vec<UploadedFile>,
    messages: Vec<LiveChatMessage>,
    enable_prompt_cache: bool,
    enable_code_execution: bool,
    container_id: Option<String>,
) -> LiveChatRequest {
    LiveChatRequest {
        model: "claude-sonnet-5-5".to_string(),
        system: if enable_code_execution {
            "Analysiere".to_string()
        } else {
            String::new()
        },
        files,
        messages,
        thinking_effort: None,
        max_output_tokens: 1024,
        enable_prompt_cache,
        enable_code_execution,
        artifact_entry: None,
        artifact_row_key: None,
        container_id,
    }
}

fn assert_cu_multipart_uploads(reqs: &[CapturedRequest]) {
    let expected = [
        ("bericht.pdf", "application/pdf"),
        ("daten.csv", "text/plain"),
        ("daten.json", "text/plain"),
        (
            "umsatz.xlsx",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        ("alt.xls", "application/vnd.ms-excel"),
        (
            "bericht.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
        (
            "folien.pptx",
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
        ("bild.png", "image/png"),
    ];
    for (idx, (name, mime)) in expected.iter().enumerate() {
        assert_multipart_mime(&reqs[idx], name, mime);
    }
}

fn assert_cu_prefix_body(body: &Value) {
    let content = body["messages"][0]["content"].as_array().unwrap();
    let expected = json!([
        { "type": "document", "source": { "type": "file", "file_id": "file_pdf" } },
        { "type": "container_upload", "file_id": "file_csv" },
        { "type": "image", "source": { "type": "file", "file_id": "file_png" } },
        { "type": "container_upload", "file_id": "file_xlsx" },
        {
            "type": "container_upload",
            "file_id": "file_pptx",
            "cache_control": { "type": "ephemeral", "ttl": CLAUDE_CACHE_TTL }
        },
        { "type": "text", "text": "Runde 1" }
    ]);
    assert_eq!(Value::Array(content.clone()), expected);
}

fn assert_cu_uploads_and_bodies(reqs: &[CapturedRequest]) {
    assert_eq!(reqs.len(), 11);
    assert_cu_multipart_uploads(reqs);

    let body1: Value = serde_json::from_str(&reqs[8].body).unwrap();
    assert_cu_prefix_body(&body1);

    let body2: Value = serde_json::from_str(&reqs[9].body).unwrap();
    assert_eq!(body2["container"], "cntr_cu_1");
    assert_eq!(body2["messages"][0], body1["messages"][0]);

    let body3: Value = serde_json::from_str(&reqs[10].body).unwrap();
    assert!(body3.get("tools").is_none());
    let types: Vec<&str> = body3["messages"][0]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|b| b["type"].as_str())
        .collect();
    assert_eq!(
        types,
        vec!["document", "document", "document", "image", "text"]
    );
}

#[tokio::test]
async fn claude_container_upload_blocks_mimes_cache_prefix_and_validation() {
    let (base_url, captured) = spawn_mock_server(claude_container_upload_mock_responses()).await;
    let dir = tempfile::tempdir().unwrap();
    let provider = make_claude_mock_provider("cl-cu-key", base_url, dir.path());

    for bad in ["alt.doc", "alt.odt", "alt.ppt"] {
        assert!(
            provider
                .upload_file(bad, b"bytes", "application/octet-stream")
                .await
                .is_err(),
            "{bad} muss abgelehnt werden"
        );
    }

    let uploaded = upload_container_test_files(&provider).await;
    let user_msg = |text: &str| LiveChatMessage {
        role: LiveChatRole::User,
        text: text.to_string(),
        replay_steps: Vec::new(),
    };

    // Ohne Code-Ausführung müssen moderne Office-Dateien vor jedem HTTP-Call scheitern.
    for office in &uploaded[3..7] {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let req = make_cu_request(
            vec![office.clone()],
            vec![user_msg("Lies Datei")],
            false,
            false,
            None,
        );
        let err = provider.send_message_stream(req, tx).await.unwrap_err();
        assert!(matches!(err, CoreError::Validation(_)));
    }
    assert_eq!(captured.lock().unwrap().len(), 8);

    // Mit Code-Ausführung + 1h-Cache: stabile Prefix-Reihenfolge & container_upload.
    let mixed = vec![
        uploaded[0].clone(),
        uploaded[1].clone(),
        uploaded[7].clone(),
        uploaded[3].clone(),
        uploaded[6].clone(),
    ];
    let (tx1, _rx1) = tokio::sync::mpsc::unbounded_channel();
    let req1 = make_cu_request(mixed.clone(), vec![user_msg("Runde 1")], true, true, None);
    provider.send_message_stream(req1, tx1).await.unwrap();

    // Multi-Turn mit container_id behält identischen messages[0]-Prefix.
    let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
    let req2 = make_cu_request(
        mixed,
        vec![
            user_msg("Runde 1"),
            LiveChatMessage {
                role: LiveChatRole::Assistant,
                text: "OK".to_string(),
                replay_steps: Vec::new(),
            },
            user_msg("Runde 2"),
        ],
        true,
        true,
        Some("cntr_cu_1".to_string()),
    );
    provider.send_message_stream(req2, tx2).await.unwrap();

    // Ohne Code-Ausführung bleiben PDF, CSV, JSON und Bild unverändert document/image.
    let (tx3, _rx3) = tokio::sync::mpsc::unbounded_channel();
    let req3 = make_cu_request(
        vec![
            uploaded[0].clone(),
            uploaded[1].clone(),
            uploaded[2].clone(),
            uploaded[7].clone(),
        ],
        vec![user_msg("Ohne Code")],
        false,
        false,
        None,
    );
    provider.send_message_stream(req3, tx3).await.unwrap();

    assert_cu_uploads_and_bodies(&captured.lock().unwrap());
}

#[tokio::test]
async fn claude_runner_validates_modern_office_against_code_execution_flag() {
    let HarnessBundle { runner, .. } = {
        let dir = tempfile::tempdir().unwrap();
        let sse = "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n";
        let (base_url, _) = spawn_mock_server(vec![
            (
                200,
                "application/json",
                json!({ "id": "f_xlsx" }).to_string(),
            ),
            (
                200,
                "application/json",
                json!({ "id": "f_docx" }).to_string(),
            ),
            (200, "text/event-stream", sse.to_string()),
            (200, "text/event-stream", sse.to_string()),
        ])
        .await;
        let provider = make_claude_mock_provider("cl-run-key", base_url, dir.path());
        let (runner, store) = make_runner_with_provider(provider, dir.path());
        HarnessBundle {
            _dir: dir,
            runner,
            store,
        }
    };

    let files_dir = tempfile::tempdir().unwrap();
    let xlsx = files_dir.path().join("umsatz.xlsx");
    let docx = files_dir.path().join("bericht.docx");
    let doc = files_dir.path().join("alt.doc");
    let csv = files_dir.path().join("daten.csv");
    std::fs::write(&xlsx, b"xlsx").unwrap();
    std::fs::write(&docx, b"docx").unwrap();
    std::fs::write(&doc, b"doc").unwrap();
    std::fs::write(&csv, b"a,b\n1,2").unwrap();

    // code=false lehnt .xlsx/.docx ab, akzeptiert aber .csv
    let mut r_off = simple_claude_req(None, false, "Prüfen");
    r_off.file_paths = vec![xlsx.display().to_string(), docx.display().to_string()];
    let err_off = runner.start_turn(r_off).await.err().unwrap().to_string();
    assert!(err_off.contains("umsatz.xlsx") && err_off.contains("bericht.docx"));

    // code=true akzeptiert .xlsx/.docx, lehnt aber .doc weiterhin ab
    let mut r_doc = simple_claude_req(None, true, "Alt");
    r_doc.file_paths = vec![doc.display().to_string()];
    assert!(runner.start_turn(r_doc).await.is_err());

    let mut r_on = simple_claude_req(None, true, "Analysieren");
    r_on.file_paths = vec![xlsx.display().to_string(), docx.display().to_string()];
    let task = runner.start_turn(r_on).await.unwrap();
    let session_id = task.session_id.clone();
    Arc::clone(&runner).stream_turn(task).await;

    // Retry mit code=false muss .xlsx/.docx ablehnen; code=true erlaubt Retry
    let mut retry_off = simple_retry_req(&session_id, Provider::Claude, "claude-sonnet-5-5");
    retry_off.file_paths = vec![xlsx.display().to_string()];
    retry_off.code = false;
    assert!(runner.start_retry_turn(retry_off).await.is_err());

    let mut retry_on = simple_retry_req(&session_id, Provider::Claude, "claude-sonnet-5-5");
    retry_on.file_paths = vec![xlsx.display().to_string(), docx.display().to_string()];
    retry_on.code = true;
    let retry_task = runner.start_retry_turn(retry_on).await.unwrap();
    Arc::clone(&runner).stream_turn(retry_task).await;
}

struct HarnessBundle {
    _dir: tempfile::TempDir,
    runner: Arc<LiveChatRunner>,
    #[allow(dead_code)]
    store: Arc<Mutex<JobStore>>,
}
