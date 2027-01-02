//! Offline-IPC-Tests gegen die echten Tauri-Commands mittels `tauri::test`.
//!
//! Alle Tests laufen vollständig offline mit `JobStore::open_in_memory()`,
//! `ArtifactStore` in einem temporären Verzeichnis und Fake-Provider-Implementierungen.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aibui_core::{
    AppPaths, ArtifactKind, ArtifactStore, AutoNameConfig, BatchJobHandle, BatchPollResult,
    BatchProvider, BatchStartRequest, CoreError, DEFAULT_NAME_MODEL, DEFAULT_NAME_THINK,
    DriveCredentialCandidate, DriveCredentialsSource, DriveFileItem, DriveImportBatchResult,
    DriveImportResult, DriveItemKind, DriveSetupPage, DriveStatus, ExecutionMode,
    InMemorySecretStore, JobEntry, JobEvent, JobNamer, JobRow, JobRunner, JobStatus, JobStore,
    KeySource, KeyStatus, LabelChoice, LiveChatEvent, LiveChatProvider, LiveChatProviderFactory,
    LiveChatRequest, LiveChatRunner, LiveChatSeed, LiveChatStreamEvent, MIME_PDF, PriceBook,
    Provider, ProviderFactory, RetryLiveChatRequest, ReusedInputs, RowFile, SendLiveChatRequest,
    StartJobRequest, StartedLiveChatTurn, TALK_BEGIN, TALK_NEW, TokenUsage, UploadedFile,
    choose_label,
};
use aibui_desktop_lib::{
    AppState, ArtifactPreviewDto, DriveBackend, JOB_EVENT_NAME, LIVE_CHAT_EVENT_NAME, SystemOpener,
    TauriEventSink, TauriLiveChatEventSink, register_commands,
};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jiff::ZonedDateTime;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tauri::test::{INVOKE_KEY, MockRuntime, mock_builder, mock_context, noop_assets};
use tauri::{App, Listener, Manager, WebviewWindow, WebviewWindowBuilder};
use tempfile::TempDir;

#[derive(Default)]
struct FakeProviderState {
    poll_results: VecDeque<Result<BatchPollResult, CoreError>>,
    cancelled: Vec<String>,
    poll_calls: usize,
}

struct FakeBatchProvider {
    state: Arc<Mutex<FakeProviderState>>,
}

#[async_trait]
impl BatchProvider for FakeBatchProvider {
    fn provider(&self) -> Provider {
        Provider::Gemini
    }

    async fn upload_file(
        &self,
        filename: &str,
        _bytes: &[u8],
        mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        Ok(UploadedFile {
            id: format!("files/{filename}"),
            original_name: filename.to_string(),
            mime_type: mime_type.to_string(),
            sha256: "deadbeef".to_string(),
        })
    }

    async fn start_batch(&self, request: BatchStartRequest) -> Result<BatchJobHandle, CoreError> {
        let prompts = request
            .prompts
            .iter()
            .enumerate()
            .map(|(idx, prompt)| (format!("prompt-{}", idx + 1), prompt.clone()))
            .collect();
        Ok(BatchJobHandle::batch("batches/fake-1", prompts))
    }

    async fn poll_batch(&self, _handle: &BatchJobHandle) -> Result<BatchPollResult, CoreError> {
        let mut guard = self.state.lock().unwrap();
        guard.poll_calls += 1;
        guard.poll_results.pop_front().unwrap_or_else(|| {
            Ok(BatchPollResult {
                status: JobStatus::Running,
                provider_state: "JOB_STATE_RUNNING".to_string(),
                rows: None,
                error: None,
                api_model: None,
            })
        })
    }

    async fn cancel_batch(&self, handle: &BatchJobHandle) -> Result<(), CoreError> {
        self.state
            .lock()
            .unwrap()
            .cancelled
            .push(handle.job_name.clone());
        Ok(())
    }
}

#[derive(Default)]
struct FakeNamerState {
    results: VecDeque<Result<String, CoreError>>,
    calls: Vec<(Vec<String>, AutoNameConfig)>,
}

struct FakeNamer {
    state: Arc<Mutex<FakeNamerState>>,
}

#[async_trait]
impl JobNamer for FakeNamer {
    async fn choose_job_label(
        &self,
        typed: &str,
        provider: Provider,
        mode: ExecutionMode,
        prompts: &[String],
        auto_enabled: bool,
        config: &AutoNameConfig,
    ) -> LabelChoice {
        let generator = || self.generate_job_name(prompts, config);
        choose_label(
            typed,
            provider,
            mode,
            &ZonedDateTime::now(),
            auto_enabled,
            Some(generator),
        )
        .await
    }

    async fn generate_job_name(
        &self,
        prompts: &[String],
        config: &AutoNameConfig,
    ) -> Result<String, CoreError> {
        let mut guard = self.state.lock().unwrap();
        guard.calls.push((prompts.to_vec(), config.clone()));
        guard
            .results
            .pop_front()
            .unwrap_or_else(|| Ok("Erzeugter Titel".to_string()))
    }
}

struct FakeFactory {
    provider: Arc<FakeBatchProvider>,
    fail_with: Mutex<Option<String>>,
    namer: Mutex<Option<Arc<dyn JobNamer>>>,
    namer_error: Mutex<Option<String>>,
    create_calls: Mutex<HashMap<Provider, usize>>,
}

impl FakeFactory {
    fn create_calls(&self, provider: Provider) -> usize {
        self.create_calls
            .lock()
            .unwrap()
            .get(&provider)
            .copied()
            .unwrap_or(0)
    }
}

impl ProviderFactory for FakeFactory {
    fn create(&self, provider: Provider) -> Result<Arc<dyn BatchProvider>, CoreError> {
        *self
            .create_calls
            .lock()
            .unwrap()
            .entry(provider)
            .or_insert(0) += 1;
        if provider == Provider::OpenAi {
            return Err(CoreError::Validation(
                "Der OpenAI-Provider ist noch nicht angebunden (folgt mit Issue #4).".to_string(),
            ));
        }
        if let Some(msg) = self.fail_with.lock().unwrap().clone() {
            return Err(CoreError::Validation(msg));
        }
        Ok(Arc::clone(&self.provider) as Arc<dyn BatchProvider>)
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

#[derive(Default)]
struct RecordingOpenerState {
    opened: Vec<PathBuf>,
    fail_with: Option<String>,
}

struct RecordingOpener {
    state: Arc<Mutex<RecordingOpenerState>>,
}

impl SystemOpener for RecordingOpener {
    fn open_path(&self, path: &Path) -> Result<(), String> {
        let mut guard = self.state.lock().unwrap();
        if let Some(msg) = guard.fail_with.clone() {
            return Err(msg);
        }
        guard.opened.push(path.to_path_buf());
        Ok(())
    }
}

enum FakeDownloadOutcome {
    Save { name: String, bytes: Vec<u8> },
    Return(Result<RowFile, CoreError>),
}

struct FakeLiveState {
    hang: bool,
    sent_partial: Option<Arc<tokio::sync::Notify>>,
    requests: Vec<LiveChatRequest>,
    reply_text: Option<String>,
    artifact_store: ArtifactStore,
    artifact_payload: Option<(String, String, Vec<u8>)>,
    download_results: VecDeque<FakeDownloadOutcome>,
    download_calls: usize,
}

struct FakeLiveProvider {
    state: Arc<Mutex<FakeLiveState>>,
}

#[async_trait]
impl LiveChatProvider for FakeLiveProvider {
    fn provider(&self) -> Provider {
        Provider::Gemini
    }

    async fn upload_file(
        &self,
        filename: &str,
        _bytes: &[u8],
        mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        Ok(UploadedFile {
            id: format!("files/{filename}"),
            original_name: filename.to_string(),
            mime_type: mime_type.to_string(),
            sha256: "livehash".to_string(),
        })
    }

    async fn send_message_stream(
        &self,
        request: LiveChatRequest,
        events: tokio::sync::mpsc::UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        let (hang, notify, reply_text, artifact_store, artifact_payload) = {
            let mut guard = self.state.lock().unwrap();
            guard.requests.push(request.clone());
            (
                guard.hang,
                guard.sent_partial.clone(),
                guard
                    .reply_text
                    .clone()
                    .unwrap_or_else(|| "Streaming-Antwort".to_string()),
                guard.artifact_store.clone(),
                guard.artifact_payload.clone(),
            )
        };
        let _ = events.send(LiveChatStreamEvent::ThinkingDelta {
            text: "Überlege…".to_string(),
        });
        let _ = events.send(LiveChatStreamEvent::TextDelta {
            text: reply_text.clone(),
        });
        if hang {
            if let Some(n) = notify {
                n.notify_one();
            }
            std::future::pending::<()>().await;
            return Ok(());
        }
        let mut row = sample_row("prompt-1", "", &reply_text);
        row.thinking = Some("Überlege…".to_string());
        row.model = request.model;
        row.replay_steps = vec![json!({ "type": "thought", "signature": "ipc-signatur" })];
        if let Some((file_id, file_name, bytes)) = artifact_payload {
            let entry = request.artifact_entry.as_deref().unwrap_or("live");
            let row_key = request.artifact_row_key.as_deref().unwrap_or("prompt-1");
            let saved = artifact_store
                .save_artifact(entry, row_key, &file_id, &file_name, &bytes)
                .expect("Fake-Artefakt sichern");
            row.files.push(saved);
        }
        let _ = events.send(LiveChatStreamEvent::Completed { row: Box::new(row) });
        Ok(())
    }

    async fn download_artifact(
        &self,
        entry_name: &str,
        row_key: &str,
        file_id: &str,
    ) -> Result<RowFile, CoreError> {
        let (store, outcome) = {
            let mut guard = self.state.lock().unwrap();
            guard.download_calls += 1;
            (
                guard.artifact_store.clone(),
                guard.download_results.pop_front(),
            )
        };
        match outcome {
            Some(FakeDownloadOutcome::Save { name, bytes }) => {
                store.save_artifact(entry_name, row_key, file_id, &name, &bytes)
            }
            Some(FakeDownloadOutcome::Return(result)) => result,
            None => Ok(RowFile {
                id: file_id.to_string(),
                name: None,
                path: None,
                size: None,
                error: Some("Kein Fake-Download konfiguriert.".to_string()),
            }),
        }
    }
}

struct FakeLiveFactory {
    provider: Arc<FakeLiveProvider>,
    namer: Mutex<Option<Arc<dyn JobNamer>>>,
    fail_with: Mutex<Option<String>>,
}

impl LiveChatProviderFactory for FakeLiveFactory {
    fn create_live_chat(
        &self,
        _provider: Provider,
    ) -> Result<Arc<dyn LiveChatProvider>, CoreError> {
        if let Some(msg) = self.fail_with.lock().unwrap().clone() {
            return Err(CoreError::Provider {
                provider: "Claude".to_string(),
                message: msg,
            });
        }
        Ok(Arc::clone(&self.provider) as Arc<dyn LiveChatProvider>)
    }

    fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
        Ok(self.namer.lock().unwrap().clone())
    }
}

struct FakeDriveState {
    status: DriveStatus,
    files: Vec<DriveFileItem>,
    import_result: DriveImportBatchResult,
    fail_list: Option<String>,
    candidates: Vec<DriveCredentialCandidate>,
    opened_pages: Vec<DriveSetupPage>,
}

struct FakeDriveBackend {
    state: Arc<Mutex<FakeDriveState>>,
}

#[async_trait]
impl DriveBackend for FakeDriveBackend {
    async fn status(&self) -> DriveStatus {
        self.state.lock().unwrap().status.clone()
    }

    async fn install_credentials(&self, _source_path: PathBuf) -> Result<DriveStatus, String> {
        let mut guard = self.state.lock().unwrap();
        guard.status.credentials_configured = true;
        guard.status.credentials_source = DriveCredentialsSource::File;
        guard.status.custom_credentials_present = true;
        guard.status.credentials_error = None;
        Ok(guard.status.clone())
    }

    async fn install_credentials_json(&self, raw_json: String) -> Result<DriveStatus, String> {
        aibui_core::parse_credentials_json(&raw_json, false).map_err(|err| err.to_string())?;
        let mut guard = self.state.lock().unwrap();
        guard.status.credentials_configured = true;
        guard.status.credentials_source = DriveCredentialsSource::File;
        guard.status.custom_credentials_present = true;
        guard.status.credentials_error = None;
        Ok(guard.status.clone())
    }

    async fn install_credentials_pair(
        &self,
        client_id: String,
        client_secret: String,
        project_id: Option<String>,
    ) -> Result<DriveStatus, String> {
        aibui_core::build_credentials_json(&client_id, &client_secret, project_id.as_deref())
            .map_err(|err| err.to_string())?;
        let mut guard = self.state.lock().unwrap();
        guard.status.credentials_configured = true;
        guard.status.credentials_source = DriveCredentialsSource::File;
        guard.status.custom_credentials_present = true;
        guard.status.credentials_error = None;
        Ok(guard.status.clone())
    }

    async fn remove_credentials(&self) -> Result<DriveStatus, String> {
        let mut guard = self.state.lock().unwrap();
        guard.status.custom_credentials_present = false;
        guard.status.credentials_error = None;
        guard.status.connected = false;
        if guard.status.embedded_credentials_available {
            guard.status.credentials_configured = true;
            guard.status.credentials_source = DriveCredentialsSource::Embedded;
        } else {
            guard.status.credentials_configured = false;
            guard.status.credentials_source = DriveCredentialsSource::None;
        }
        Ok(guard.status.clone())
    }

    async fn discover_credentials(&self) -> Result<Vec<DriveCredentialCandidate>, String> {
        Ok(self.state.lock().unwrap().candidates.clone())
    }

    async fn open_setup_page(&self, page: DriveSetupPage) -> Result<(), String> {
        self.state.lock().unwrap().opened_pages.push(page);
        Ok(())
    }

    async fn connect(&self) -> Result<DriveStatus, String> {
        let mut guard = self.state.lock().unwrap();
        if !guard.status.credentials_configured {
            return Err("credentials.json fehlt.".to_string());
        }
        guard.status.connected = true;
        guard.status.token_expired = false;
        Ok(guard.status.clone())
    }

    async fn disconnect(&self) -> Result<DriveStatus, String> {
        let mut guard = self.state.lock().unwrap();
        guard.status.connected = false;
        guard.status.token_expired = false;
        Ok(guard.status.clone())
    }

    async fn list_files(&self, _search: Option<String>) -> Result<Vec<DriveFileItem>, String> {
        let guard = self.state.lock().unwrap();
        if let Some(ref msg) = guard.fail_list {
            return Err(msg.clone());
        }
        Ok(guard.files.clone())
    }

    async fn import_files(&self, _refs: Vec<String>) -> Result<DriveImportBatchResult, String> {
        Ok(self.state.lock().unwrap().import_result.clone())
    }
}

struct Harness {
    _tmp: TempDir,
    _app: App<MockRuntime>,
    webview: WebviewWindow<MockRuntime>,
    store: Arc<Mutex<JobStore>>,
    provider_state: Arc<Mutex<FakeProviderState>>,
    factory: Arc<FakeFactory>,
    artifacts: ArtifactStore,
    opener_state: Arc<Mutex<RecordingOpenerState>>,
    events: Arc<Mutex<Vec<JobEvent>>>,
    live_state: Arc<Mutex<FakeLiveState>>,
    live_factory: Arc<FakeLiveFactory>,
    live_events: Arc<Mutex<Vec<LiveChatEvent>>>,
    drive_state: Arc<Mutex<FakeDriveState>>,
}

fn make_test_paths(root: &Path) -> AppPaths {
    AppPaths::from_dirs(root.join("conf"), root.join("data"))
}

impl FakeLiveState {
    fn new(artifact_store: ArtifactStore) -> Self {
        Self {
            hang: false,
            sent_partial: None,
            requests: Vec::new(),
            reply_text: None,
            artifact_store,
            artifact_payload: None,
            download_results: VecDeque::new(),
            download_calls: 0,
        }
    }
}

impl FakeDriveState {
    fn new(paths: &AppPaths) -> Self {
        Self {
            status: DriveStatus {
                credentials_configured: false,
                credentials_source: DriveCredentialsSource::None,
                embedded_credentials_available: false,
                custom_credentials_present: false,
                credentials_path: paths.credentials_file.display().to_string(),
                credentials_error: None,
                connected: false,
                token_expired: false,
            },
            files: Vec::new(),
            import_result: DriveImportBatchResult::default(),
            fail_list: None,
            candidates: Vec::new(),
            opened_pages: Vec::new(),
        }
    }
}

fn attach_event_listeners(
    app: &App<MockRuntime>,
    events: Arc<Mutex<Vec<JobEvent>>>,
    live_events: Arc<Mutex<Vec<LiveChatEvent>>>,
) {
    app.listen(JOB_EVENT_NAME, move |event| {
        if let Ok(parsed) = serde_json::from_str::<JobEvent>(event.payload()) {
            events.lock().unwrap().push(parsed);
        }
    });
    app.listen(LIVE_CHAT_EVENT_NAME, move |event| {
        if let Ok(parsed) = serde_json::from_str::<LiveChatEvent>(event.payload()) {
            live_events.lock().unwrap().push(parsed);
        }
    });
}

impl Harness {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("Temporärverzeichnis erstellen");
        let paths = make_test_paths(tmp.path());
        let data_dir = paths.data_dir.clone();
        let store = Arc::new(Mutex::new(
            JobStore::open_in_memory().expect("In-Memory-SQLite öffnen"),
        ));
        let provider_state = Arc::new(Mutex::new(FakeProviderState::default()));
        let provider = Arc::new(FakeBatchProvider {
            state: Arc::clone(&provider_state),
        });
        let factory = Arc::new(FakeFactory {
            provider,
            fail_with: Mutex::new(None),
            namer: Mutex::new(None),
            namer_error: Mutex::new(None),
            create_calls: Mutex::new(HashMap::new()),
        });
        let artifacts = ArtifactStore::new(data_dir);
        let opener_state = Arc::new(Mutex::new(RecordingOpenerState::default()));
        let opener = Arc::new(RecordingOpener {
            state: Arc::clone(&opener_state),
        });
        let events = Arc::new(Mutex::new(Vec::new()));
        let live_state = Arc::new(Mutex::new(FakeLiveState::new(artifacts.clone())));
        let live_provider = Arc::new(FakeLiveProvider {
            state: Arc::clone(&live_state),
        });
        let live_factory = Arc::new(FakeLiveFactory {
            provider: live_provider,
            namer: Mutex::new(None),
            fail_with: Mutex::new(None),
        });
        let live_events = Arc::new(Mutex::new(Vec::new()));
        let drive_state = Arc::new(Mutex::new(FakeDriveState::new(&paths)));
        let drive_backend: Arc<dyn DriveBackend> = Arc::new(FakeDriveBackend {
            state: Arc::clone(&drive_state),
        });

        let app_state = AppState {
            paths,
            store: Arc::clone(&store),
            secrets: Arc::new(InMemorySecretStore::default()),
            prices: PriceBook::built_in(),
            opener,
        };
        let app = register_commands(mock_builder().manage(app_state))
            .build(mock_context(noop_assets()))
            .expect("Mock-Tauri-App erstellen");

        let sink = Arc::new(TauriEventSink::new(app.handle().clone()));
        let live_sink = Arc::new(TauriLiveChatEventSink::new(app.handle().clone()));
        let runner = Arc::new(JobRunner::new(
            Arc::clone(&store),
            Arc::clone(&factory) as Arc<dyn ProviderFactory>,
            Arc::clone(&sink) as Arc<dyn aibui_core::JobEventSink>,
            artifacts.clone(),
        ));
        let live_runner = Arc::new(LiveChatRunner::new(
            Arc::clone(&store),
            Arc::clone(&live_factory) as Arc<dyn LiveChatProviderFactory>,
            sink,
            live_sink,
            artifacts.clone(),
        ));
        assert!(app.manage(runner), "JobRunner sollte verwaltet werden");
        assert!(
            app.manage(live_runner),
            "LiveChatRunner sollte verwaltet werden"
        );
        assert!(
            app.manage(drive_backend),
            "DriveBackend sollte verwaltet werden"
        );
        attach_event_listeners(&app, Arc::clone(&events), Arc::clone(&live_events));

        let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .expect("Mock-Webview erstellen");

        Self {
            _tmp: tmp,
            _app: app,
            webview,
            store,
            provider_state,
            factory,
            artifacts,
            opener_state,
            events,
            live_state,
            live_factory,
            live_events,
            drive_state,
        }
    }

    fn invoke_raw(&self, cmd: &str, body: Value) -> Result<Value, Value> {
        let url = if cfg!(any(windows, target_os = "android")) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        }
        .parse()
        .expect("gültige Test-URL");

        tauri::test::get_ipc_response(
            &self.webview,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url,
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        )
        .map(|resp| resp.deserialize::<Value>().expect("JSON-Antwort"))
    }

    fn invoke<T: DeserializeOwned>(&self, cmd: &str, body: Value) -> Result<T, String> {
        match self.invoke_raw(cmd, body) {
            Ok(val) => Ok(serde_json::from_value(val).expect("Antwort deserialisieren")),
            Err(err) => Err(err
                .as_str()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| err.to_string())),
        }
    }

    fn insert_job(&self, entry: &JobEntry) {
        self.store
            .lock()
            .unwrap()
            .upsert_job(entry)
            .expect("Test-Job einfügen");
    }

    fn wait_until<F: Fn() -> bool>(&self, timeout: Duration, predicate: F) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if predicate() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        predicate()
    }
}

fn base_start_request() -> StartJobRequest {
    StartJobRequest {
        provider: Provider::Gemini,
        mode: ExecutionMode::Batch,
        model: "gemini-4-carbon".to_string(),
        label: "IPC-Testlauf".to_string(),
        file_paths: Vec::new(),
        system: "Antworte knapp.".to_string(),
        prompts_text: "Was ist Rust?".to_string(),
        think: "medium".to_string(),
        max_out: 32_768,
        cache: false,
        code: false,
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    }
}

fn sample_job(name: &str, status: JobStatus, rows: Vec<JobRow>) -> JobEntry {
    JobEntry {
        name: name.to_string(),
        provider: Provider::Gemini,
        mode: ExecutionMode::Batch,
        label: "Beispieljob".to_string(),
        model: "gemini-4-carbon".to_string(),
        files: vec!["bericht.pdf".to_string()],
        file_paths: Vec::new(),
        prompts: BTreeMap::from([("prompt-1".to_string(), "Erste Frage".to_string())]),
        system: "Systemregel".to_string(),
        think: "high".to_string(),
        max_out: 32_768,
        cache: None,
        code: Some(true),
        interactions: None,
        description: None,
        created: "2026-12-20T18:00:00".to_string(),
        status,
        provider_state: None,
        api_model: None,
        container_id: None,
        error: None,
        rows,
    }
}

fn sample_row(key: &str, prompt: &str, text: &str) -> JobRow {
    JobRow {
        key: key.to_string(),
        prompt: prompt.to_string(),
        text: text.to_string(),
        thinking: None,
        model: "gemini-4-carbon".to_string(),
        finish: "STOP".to_string(),
        usage: TokenUsage {
            input: 100,
            cached: 0,
            thinking: 0,
            output: 25,
            tool: 0,
            raw: Value::Null,
        },
        error: None,
        secs: Some(3),
        files: Vec::new(),
        replay_steps: Vec::new(),
    }
}

#[test]
fn start_job_rejects_invalid_requests_without_persisting() {
    let h = Harness::new();

    let mut openai = base_start_request();
    openai.provider = Provider::OpenAi;
    let err = h
        .invoke::<String>("start_job", json!({ "request": openai }))
        .unwrap_err();
    assert!(err.contains("#4"), "unerwarteter Fehler: {err}");

    let mut empty_prompt = base_start_request();
    empty_prompt.prompts_text = "   \n---\n   ".to_string();
    assert!(
        h.invoke::<String>("start_job", json!({ "request": empty_prompt }))
            .is_err()
    );

    let mut bad_max = base_start_request();
    bad_max.max_out = 0;
    assert!(
        h.invoke::<String>("start_job", json!({ "request": bad_max }))
            .is_err()
    );

    let mut missing_file = base_start_request();
    missing_file.file_paths = vec!["/gibts/nicht/datei.pdf".to_string()];
    assert!(
        h.invoke::<String>("start_job", json!({ "request": missing_file }))
            .is_err()
    );

    *h.factory.fail_with.lock().unwrap() = Some("Kein API-Key vorhanden.".to_string());
    let key_err = h
        .invoke::<String>("start_job", json!({ "request": base_start_request() }))
        .unwrap_err();
    assert!(
        key_err.contains("API-Key"),
        "unerwarteter Fehler: {key_err}"
    );

    assert!(h.store.lock().unwrap().list_jobs(None).unwrap().is_empty());
}

#[test]
fn start_job_replaces_placeholder_and_emits_updated_event() {
    let h = Harness::new();

    let placeholder = h
        .invoke::<String>("start_job", json!({ "request": base_start_request() }))
        .expect("start_job sollte gelingen");
    assert!(placeholder.starts_with("lokal/"));

    let replaced = h.wait_until(Duration::from_secs(5), || {
        h.store
            .lock()
            .unwrap()
            .get_job("batches/fake-1")
            .unwrap()
            .is_some()
    });
    assert!(
        replaced,
        "Platzhalter wurde nicht durch batches/fake-1 ersetzt"
    );
    assert!(
        h.store
            .lock()
            .unwrap()
            .get_job(&placeholder)
            .unwrap()
            .is_none()
    );

    let saw_updated_event = h.wait_until(Duration::from_secs(2), || {
        h.events.lock().unwrap().iter().any(|ev| {
            matches!(
                ev,
                JobEvent::Updated {
                    name,
                    previous_name: Some(prev),
                    status: JobStatus::Running,
                } if name == "batches/fake-1" && prev == &placeholder
            )
        })
    });
    assert!(saw_updated_event, "erwartetes JobEvent::Updated fehlt");
}

#[test]
fn delete_job_removes_entry_and_artifacts_and_guards_submitting() {
    let h = Harness::new();

    let deletable = sample_job("batches/del-1", JobStatus::Succeeded, Vec::new());
    h.insert_job(&deletable);
    let artifact_dir = h
        .artifacts
        .artifact_folder("batches/del-1", "prompt-1", "f1");
    fs::create_dir_all(&artifact_dir).unwrap();
    fs::write(artifact_dir.join("bild.png"), b"png").unwrap();

    assert_eq!(
        h.invoke::<bool>("delete_job", json!({ "name": "batches/del-1" })),
        Ok(true)
    );
    assert!(
        h.store
            .lock()
            .unwrap()
            .get_job("batches/del-1")
            .unwrap()
            .is_none()
    );
    assert!(!artifact_dir.exists());

    let saw_removed = h.wait_until(Duration::from_secs(2), || {
        h.events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, JobEvent::Removed { name } if name == "batches/del-1"))
    });
    assert!(saw_removed, "erwartetes JobEvent::Removed fehlt");

    assert_eq!(
        h.invoke::<bool>("delete_job", json!({ "name": "batches/unbekannt" })),
        Ok(false)
    );

    let submitting = sample_job("lokal/busy", JobStatus::Submitting, Vec::new());
    h.insert_job(&submitting);
    assert!(
        h.invoke::<bool>("delete_job", json!({ "name": "lokal/busy" }))
            .is_err()
    );
    assert!(
        h.store
            .lock()
            .unwrap()
            .get_job("lokal/busy")
            .unwrap()
            .is_some()
    );
}

#[test]
fn reuse_job_inputs_separates_existing_and_missing_files() {
    let h = Harness::new();
    let existing = h._tmp.path().join("vorhanden.pdf");
    fs::write(&existing, b"pdf").unwrap();
    let missing = h._tmp.path().join("fehlt.pdf");

    let mut job = sample_job("batches/reuse-1", JobStatus::Succeeded, Vec::new());
    job.file_paths = vec![
        existing.display().to_string(),
        missing.display().to_string(),
    ];
    h.insert_job(&job);

    let reused = h
        .invoke::<ReusedInputs>("reuse_job_inputs", json!({ "name": "batches/reuse-1" }))
        .expect("reuse_job_inputs sollte gelingen");
    assert_eq!(reused.file_paths, vec![existing.display().to_string()]);
    assert_eq!(reused.missing_files, vec![missing.display().to_string()]);
    assert_eq!(reused.provider, Provider::Gemini);
    assert_eq!(reused.system, "Systemregel");
    assert!(!reused.note.is_empty());

    assert!(
        h.invoke::<ReusedInputs>("reuse_job_inputs", json!({ "name": "batches/missing" }))
            .is_err()
    );
}

#[test]
fn continue_job_conversation_handles_answered_and_invalid_rows() {
    let h = Harness::new();
    let rows = vec![
        sample_row("prompt-1", "Erste Frage", "Erste Antwort"),
        sample_row("prompt-2", "Ohne Antwort", "   "),
    ];
    let job = sample_job("batches/talk-1", JobStatus::Succeeded, rows);
    h.insert_job(&job);

    let reused = h
        .invoke::<ReusedInputs>(
            "continue_job_conversation",
            json!({ "name": "batches/talk-1", "rowKey": "prompt-1" }),
        )
        .expect("continue_job_conversation sollte gelingen");
    assert!(reused.prompts_text.contains(TALK_BEGIN));
    assert!(reused.prompts_text.contains("Erste Antwort"));
    assert!(reused.prompts_text.contains(TALK_NEW));

    assert!(
        h.invoke::<ReusedInputs>(
            "continue_job_conversation",
            json!({ "name": "batches/talk-1", "rowKey": "prompt-2" }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<ReusedInputs>(
            "continue_job_conversation",
            json!({ "name": "batches/talk-1", "rowKey": "prompt-99" }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<ReusedInputs>(
            "continue_job_conversation",
            json!({ "name": "batches/unbekannt", "rowKey": "prompt-1" }),
        )
        .is_err()
    );
}

#[test]
fn cancel_job_and_poll_job_now_cover_success_and_error_paths() {
    let h = Harness::new();

    let running = sample_job("batches/run-1", JobStatus::Running, Vec::new());
    h.insert_job(&running);
    h.provider_state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(BatchPollResult {
            status: JobStatus::Succeeded,
            provider_state: "JOB_STATE_SUCCEEDED".to_string(),
            rows: Some(vec![sample_row("prompt-1", "Erste Frage", "Fertig")]),
            error: None,
            api_model: None,
        }));

    h.invoke::<()>("cancel_job", json!({ "name": "batches/run-1" }))
        .expect("cancel_job sollte gelingen");
    assert_eq!(
        h.provider_state.lock().unwrap().cancelled,
        vec!["batches/run-1".to_string()]
    );
    let updated = h
        .store
        .lock()
        .unwrap()
        .get_job("batches/run-1")
        .unwrap()
        .unwrap();
    assert_eq!(updated.status, JobStatus::Succeeded);

    // Nicht laufender Job kann nicht abgebrochen werden
    assert!(
        h.invoke::<()>("cancel_job", json!({ "name": "batches/run-1" }))
            .is_err()
    );
    assert!(
        h.invoke::<()>("cancel_job", json!({ "name": "batches/unbekannt" }))
            .is_err()
    );

    // Manuelles Nachpollen auf einem neuen laufenden Job
    let running_two = sample_job("batches/run-2", JobStatus::Running, Vec::new());
    h.insert_job(&running_two);
    h.provider_state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(BatchPollResult {
            status: JobStatus::Succeeded,
            provider_state: "JOB_STATE_SUCCEEDED".to_string(),
            rows: Some(vec![sample_row("prompt-1", "Frage", "Antwort")]),
            error: None,
            api_model: None,
        }));

    h.invoke::<()>("poll_job_now", json!({ "name": "batches/run-2" }))
        .expect("poll_job_now sollte gelingen");
    let polled = h
        .store
        .lock()
        .unwrap()
        .get_job("batches/run-2")
        .unwrap()
        .unwrap();
    assert_eq!(polled.status, JobStatus::Succeeded);
    assert_eq!(h.provider_state.lock().unwrap().poll_calls, 2);

    // Unbekannter Job ist ein sicherer No-Op (Race-Schutz bei Löschung).
    assert_eq!(
        h.invoke::<()>("poll_job_now", json!({ "name": "batches/unbekannt" })),
        Ok(())
    );
    assert_eq!(h.provider_state.lock().unwrap().poll_calls, 2);

    // Fehlerpfad beim manuellen Nachpollen eines laufenden Jobs (z. B. gelöschter/fehlender Key).
    let running_three = sample_job("batches/run-3", JobStatus::Running, Vec::new());
    h.insert_job(&running_three);
    *h.factory.fail_with.lock().unwrap() = Some("API-Key fehlt".to_string());
    h.invoke::<()>("delete_api_key", json!({ "provider": "gemini" }))
        .expect("delete_api_key sollte gelingen");
    let poll_err = h
        .invoke::<()>("poll_job_now", json!({ "name": "batches/run-3" }))
        .unwrap_err();
    assert!(
        poll_err.contains("API-Key fehlt"),
        "unerwarteter Fehler: {poll_err}"
    );
    let saw_poll_error = h.wait_until(Duration::from_secs(2), || {
        h.events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, JobEvent::PollError { name, .. } if name == "batches/run-3"))
    });
    assert!(saw_poll_error, "erwartetes JobEvent::PollError fehlt");
}

fn install_namer(h: &Harness) -> Arc<Mutex<FakeNamerState>> {
    let state = Arc::new(Mutex::new(FakeNamerState::default()));
    let namer = Arc::new(FakeNamer {
        state: Arc::clone(&state),
    });
    *h.factory.namer.lock().unwrap() = Some(namer);
    state
}

fn job_label_in_store(h: &Harness, name: &str) -> String {
    h.store
        .lock()
        .unwrap()
        .get_job(name)
        .unwrap()
        .unwrap()
        .label
}

#[test]
fn update_job_details_updates_label_file_stem_description_and_rejects_invalid() {
    let h = Harness::new();
    let job = sample_job(
        "batches/edit-1",
        JobStatus::Succeeded,
        vec![sample_row("prompt-1", "Erste Frage", "Bestehende Antwort")],
    );
    h.insert_job(&job);

    let updated: Value = h
        .invoke(
            "update_job_details",
            json!({
                "name": "batches/edit-1",
                "label": "  Wie geht  \"A/B\": Test? ",
                "description": "  Notiz  ",
            }),
        )
        .expect("update_job_details sollte gelingen");
    assert_eq!(updated["label"], "Wie geht \"A/B\": Test?");
    assert_eq!(updated["file_stem"], "Wie geht -A-B- Test");
    assert_eq!(updated["description"], "Notiz");
    assert!(h.wait_until(Duration::from_secs(2), || {
        h.events.lock().unwrap().iter().any(|ev| {
            matches!(
                ev,
                JobEvent::Updated {
                    name,
                    previous_name: None,
                    status: JobStatus::Succeeded,
                } if name == "batches/edit-1"
            )
        })
    }));

    // Leerer Titel behält den bisherigen Wert, leere Beschreibung entfernt sie.
    let cleared: Value = h
        .invoke(
            "update_job_details",
            json!({
                "name": "batches/edit-1",
                "label": "   ",
                "description": " \n ",
            }),
        )
        .expect("leere Beschreibung sollte gespeichert werden");
    assert_eq!(cleared["label"], "Wie geht \"A/B\": Test?");
    assert_eq!(cleared["file_stem"], "Wie geht -A-B- Test");
    assert!(cleared["description"].is_null());

    let stored = h
        .store
        .lock()
        .unwrap()
        .get_job("batches/edit-1")
        .unwrap()
        .unwrap();
    assert_eq!(stored.description, None);
    assert_eq!(stored.rows.len(), 1);
    assert_eq!(stored.rows[0].text, "Bestehende Antwort");

    let missing_err = h
        .invoke::<Value>(
            "update_job_details",
            json!({ "name": "batches/unbekannt", "label": "Neu", "description": "" }),
        )
        .unwrap_err();
    assert!(missing_err.contains("nicht gefunden"));

    let submitting = sample_job("lokal/sub-1", JobStatus::Submitting, Vec::new());
    h.insert_job(&submitting);
    let sub_err = h
        .invoke::<Value>(
            "update_job_details",
            json!({ "name": "lokal/sub-1", "label": "Blockiert", "description": "" }),
        )
        .unwrap_err();
    assert!(sub_err.contains("Start läuft noch"));
    assert_eq!(job_label_in_store(&h, "lokal/sub-1"), "Beispieljob");
}

#[test]
fn generate_job_label_updates_only_label_with_config_and_default_fallback() {
    let h = Harness::new();
    let mut job = sample_job("batches/gen-1", JobStatus::Succeeded, Vec::new());
    job.label = "Alter Titel".to_string();
    job.description = Some("Wichtige Notiz".to_string());
    job.prompts = BTreeMap::from([
        ("prompt-1".to_string(), "Erste Frage".to_string()),
        ("prompt-2".to_string(), "Zweite Frage".to_string()),
    ]);
    h.insert_job(&job);

    let namer_state = install_namer(&h);
    namer_state
        .lock()
        .unwrap()
        .results
        .push_back(Ok("„Architektur-Entwurf: A/B“.".to_string()));
    let generated: Value = h
        .invoke(
            "generate_job_label",
            json!({
                "name": "batches/gen-1",
                "nameModel": "gemini-3.5-flash-lite",
                "nameThink": "low",
            }),
        )
        .expect("generate_job_label sollte gelingen");
    assert_eq!(generated["label"], "Architektur-Entwurf: A/B");
    assert_eq!(generated["file_stem"], "Architektur-Entwurf- A-B");
    assert_eq!(generated["description"], "Wichtige Notiz");

    let (prompts, cfg) = namer_state.lock().unwrap().calls[0].clone();
    assert_eq!(prompts, vec!["Erste Frage", "Zweite Frage"]);
    assert_eq!(cfg.model, "gemini-3.5-flash-lite");
    assert_eq!(cfg.thinking_level, "low");
    assert!(h.wait_until(Duration::from_secs(2), || {
        h.events.lock().unwrap().iter().any(|ev| {
            matches!(ev, JobEvent::Updated { name, previous_name: None, .. } if name == "batches/gen-1")
        })
    }));

    // Leere Werte fallen auf die Defaults zurück.
    namer_state
        .lock()
        .unwrap()
        .results
        .push_back(Ok("Default Konfig".to_string()));
    let fallback_cfg: Value = h
        .invoke(
            "generate_job_label",
            json!({ "name": "batches/gen-1", "nameModel": "  ", "nameThink": "" }),
        )
        .expect("Fallback auf Defaults sollte gelingen");
    assert_eq!(fallback_cfg["label"], "Default Konfig");
    let (_, default_cfg) = namer_state.lock().unwrap().calls[1].clone();
    assert_eq!(default_cfg.model, DEFAULT_NAME_MODEL);
    assert_eq!(default_cfg.thinking_level, DEFAULT_NAME_THINK);
}

#[test]
fn generate_job_label_keeps_existing_label_on_errors() {
    let h = Harness::new();
    let mut job = sample_job("batches/gen-err", JobStatus::Succeeded, Vec::new());
    job.label = "Alter Titel".to_string();
    h.insert_job(&job);

    let invoke_gen = |name: &str| {
        h.invoke::<Value>(
            "generate_job_label",
            json!({ "name": name, "nameModel": "", "nameThink": "" }),
        )
    };

    // Ohne Gemini-Key wird nichts überschrieben.
    let no_key_err = invoke_gen("batches/gen-err").unwrap_err();
    assert!(no_key_err.contains("Gemini API-Key"));
    assert_eq!(job_label_in_store(&h, "batches/gen-err"), "Alter Titel");

    let namer_state = install_namer(&h);
    namer_state
        .lock()
        .unwrap()
        .results
        .push_back(Err(CoreError::Provider {
            provider: "Gemini".to_string(),
            message: "429 Quota".to_string(),
        }));
    assert!(
        invoke_gen("batches/gen-err")
            .unwrap_err()
            .contains("429 Quota")
    );
    assert_eq!(job_label_in_store(&h, "batches/gen-err"), "Alter Titel");

    namer_state
        .lock()
        .unwrap()
        .results
        .push_back(Ok("   ".to_string()));
    assert!(
        invoke_gen("batches/gen-err")
            .unwrap_err()
            .contains("keinen Namen")
    );
    assert_eq!(job_label_in_store(&h, "batches/gen-err"), "Alter Titel");

    let mut no_prompts = sample_job("batches/no-prompts", JobStatus::Succeeded, Vec::new());
    no_prompts.prompts.clear();
    h.insert_job(&no_prompts);
    assert!(invoke_gen("batches/no-prompts").is_err());

    let submitting = sample_job("lokal/gen-sub", JobStatus::Submitting, Vec::new());
    h.insert_job(&submitting);
    assert!(invoke_gen("lokal/gen-sub").is_err());
    assert!(invoke_gen("batches/unbekannt").is_err());
}

#[test]
fn start_job_auto_naming_emits_label_chosen_for_success_and_fallback() {
    let h = Harness::new();
    let namer_state = install_namer(&h);
    namer_state
        .lock()
        .unwrap()
        .results
        .push_back(Ok("Kurzer Titel".to_string()));

    let mut req = base_start_request();
    req.label = String::new();
    req.auto_name = true;
    req.name_model = "gemini-3.5-flash-lite".to_string();
    req.name_think = "low".to_string();

    let placeholder_ok = h
        .invoke::<String>("start_job", json!({ "request": req }))
        .expect("start_job mit Auto-Naming sollte gelingen");
    assert!(h.wait_until(Duration::from_secs(5), || {
        h.events.lock().unwrap().iter().any(|ev| {
            matches!(
                ev,
                JobEvent::LabelChosen {
                    name,
                    previous_name: Some(prev),
                    label,
                    generated: true,
                    warning: None,
                } if name == "batches/fake-1" && prev == &placeholder_ok && label == "Kurzer Titel"
            )
        })
    }));
    assert_eq!(job_label_in_store(&h, "batches/fake-1"), "Kurzer Titel");

    // Zweiter Lauf: Fehler beim Auto-Naming bricht den Start nicht ab.
    assert_eq!(
        h.invoke::<bool>("delete_job", json!({ "name": "batches/fake-1" })),
        Ok(true)
    );
    h.events.lock().unwrap().clear();
    namer_state
        .lock()
        .unwrap()
        .results
        .push_back(Err(CoreError::Http("429 Quota".to_string())));

    let placeholder_warn = h
        .invoke::<String>("start_job", json!({ "request": req }))
        .expect("start_job sollte trotz Naming-Fehler starten");
    assert!(h.wait_until(Duration::from_secs(5), || {
        h.events.lock().unwrap().iter().any(|ev| {
            matches!(
                ev,
                JobEvent::LabelChosen {
                    name,
                    previous_name: Some(prev),
                    label,
                    generated: false,
                    warning: Some(w),
                } if name == "batches/fake-1"
                    && prev == &placeholder_warn
                    && label.starts_with("gemini-")
                    && w.contains("429 Quota")
            )
        })
    }));
    let started = h
        .store
        .lock()
        .unwrap()
        .get_job("batches/fake-1")
        .unwrap()
        .unwrap();
    assert_eq!(started.status, JobStatus::Running);
    assert!(started.label.starts_with("gemini-"));
}

#[test]
fn list_jobs_supports_multi_word_and_prompt_search_and_returns_file_stem() {
    let h = Harness::new();

    let mut s1 = sample_job("batches/s1", JobStatus::Succeeded, Vec::new());
    s1.label = "Analyse: Q1/2026".to_string();
    s1.description = Some("Quartalsbericht".to_string());
    s1.model = "gemini-4-carbon".to_string();
    s1.files = vec!["bilanz.pdf".to_string()];
    s1.prompts = BTreeMap::from([("prompt-1".to_string(), "Fasse Risiken zusammen".to_string())]);
    h.insert_job(&s1);

    let mut s2 = sample_job("batches/s2", JobStatus::Succeeded, Vec::new());
    s2.label = "Übersetzung EN".to_string();
    s2.description = Some("Handbuch".to_string());
    s2.model = "gemini-4-neon".to_string();
    s2.files = vec!["manual.docx".to_string()];
    s2.prompts = BTreeMap::from([("prompt-1".to_string(), "Übersetze Kapitel drei".to_string())]);
    h.insert_job(&s2);

    let mut s3 = sample_job("batches/s3", JobStatus::Succeeded, Vec::new());
    s3.label = "Code-Review".to_string();
    s3.description = None;
    s3.model = "gemini-4-carbon".to_string();
    s3.files = vec!["main.rs".to_string()];
    s3.prompts = BTreeMap::from([("prompt-1".to_string(), "Prüfe Nebenläufigkeit".to_string())]);
    h.insert_job(&s3);

    let all: Vec<Value> = h
        .invoke("list_jobs", json!({ "search": null }))
        .expect("list_jobs ohne Suche");
    assert_eq!(all.len(), 3);
    assert!(
        all.iter()
            .all(|j| { j["file_stem"].as_str().is_some_and(|stem| !stem.is_empty()) })
    );
    let s1_dto = all.iter().find(|j| j["name"] == "batches/s1").unwrap();
    assert_eq!(s1_dto["file_stem"], "Analyse- Q1-2026");

    let cases = [
        ("BILANZ risiken", vec!["batches/s1"]),
        ("gemini-4-neon handbuch", vec!["batches/s2"]),
        ("nebenläufigkeit", vec!["batches/s3"]),
        ("s2 übersetzung", vec!["batches/s2"]),
        ("bilanz handbuch", vec![]),
    ];
    for (query, expected) in cases {
        let found: Vec<Value> = h
            .invoke("list_jobs", json!({ "search": query }))
            .expect("list_jobs mit Suche");
        let names: Vec<&str> = found.iter().filter_map(|j| j["name"].as_str()).collect();
        assert_eq!(names, expected, "Suche nach „{query}“");
    }
}

fn detailed_row(
    key: &str,
    finish: &str,
    input: u64,
    output: u64,
    error: Option<Value>,
    secs: Option<u64>,
) -> JobRow {
    JobRow {
        key: key.to_string(),
        prompt: format!("Prompt für {key}"),
        text: if error.is_some() {
            String::new()
        } else {
            format!("Antwort für {key}")
        },
        thinking: None,
        model: "gemini-4-carbon".to_string(),
        finish: finish.to_string(),
        usage: TokenUsage {
            input,
            cached: 0,
            thinking: 0,
            output,
            tool: 0,
            raw: Value::Null,
        },
        error,
        secs,
        files: Vec::new(),
        replay_steps: Vec::new(),
    }
}

fn assert_batch_row_details(rows: &[Value]) {
    assert_eq!(rows.len(), 3);
    assert_eq!(
        json!([
            rows[0]["finish_notice"],
            rows[0]["error"],
            rows[0]["secs"],
            rows[0]["files"][0]["size"]
        ]),
        json!([null, null, 12, 2048])
    );

    let max_notice = &rows[1]["finish_notice"];
    assert!(
        max_notice["warning"]
            .as_str()
            .unwrap()
            .contains("Abgeschnitten")
    );
    let hint = max_notice["hint"].as_str().expect("Hintergrund-Hinweis");
    assert!(hint.contains("Hintergrund"));
    assert!(hint.contains("32.768"));
    assert_eq!(json!([rows[1]["error"], rows[1]["secs"]]), json!([null, 0]));

    assert_eq!(
        json!([
            rows[2]["error"],
            rows[2]["secs"],
            rows[2]["finish_notice"]["hint"]
        ]),
        json!([{ "message": "Interaktion 404" }, null, null])
    );
    assert!(
        rows[2]["finish_notice"]["warning"]
            .as_str()
            .unwrap()
            .contains("FAILED")
    );
}

fn assert_no_cost_breakdown(dto: &Value) {
    assert!(dto["estimated_total_usd"].is_null());
    assert!(dto["comparison_label"].is_null());
    assert!(dto["comparison_usd"].is_null());
    assert_eq!(dto["rows_usd"], json!({}));
}

#[test]
fn list_jobs_serializes_batch_costs_and_row_details() {
    let h = Harness::new();

    let mut first = detailed_row("prompt-1", "STOP", 1_000_000, 1_000_000, None, Some(12));
    first.files.push(RowFile {
        id: "file-1".to_string(),
        name: Some("diagramm.png".to_string()),
        path: None,
        size: Some(2048),
        error: None,
    });
    let second = detailed_row("prompt-2", "MAX_TOKENS", 10, 1, None, Some(0));
    let third = detailed_row(
        "prompt-3",
        "FAILED",
        0,
        0,
        Some(json!({ "message": "Interaktion 404" })),
        None,
    );

    let mut job = sample_job(
        "batches/detail-batch",
        JobStatus::Succeeded,
        vec![first, second, third],
    );
    job.created = "2026-12-19T19:30:00".to_string();
    job.prompts = BTreeMap::from([
        ("prompt-1".to_string(), "Erste Frage".to_string()),
        ("prompt-2".to_string(), "Zweite Frage".to_string()),
        ("prompt-3".to_string(), "Dritte Frage".to_string()),
    ]);
    h.insert_job(&job);

    let listed: Vec<Value> = h
        .invoke("list_jobs", json!({ "search": null }))
        .expect("list_jobs sollte gelingen");
    assert_eq!(listed.len(), 1);
    let dto = &listed[0];

    assert_eq!(
        json!([
            dto["estimated_total_usd"],
            dto["comparison_label"],
            dto["comparison_usd"],
            dto["rows_usd"]
        ]),
        json!([
            "12.000030",
            "Im Hintergrund-Modus",
            "24.00006",
            { "prompt-1": "12.0", "prompt-2": "0.000030" }
        ])
    );
    assert_batch_row_details(dto["rows"].as_array().expect("rows-Array"));
}

#[test]
fn list_jobs_serializes_background_comparison_and_notices() {
    let h = Harness::new();

    let mut bg = sample_job(
        "batches/bg-1",
        JobStatus::Succeeded,
        vec![
            detailed_row(
                "prompt-1",
                "MAX_TOKENS",
                1_000_000,
                1_000_000,
                None,
                Some(45),
            ),
            detailed_row("prompt-2", "SAFETY", 0, 0, Some(json!("Blockiert")), None),
        ],
    );
    bg.mode = ExecutionMode::Background;
    bg.created = "2026-12-19T19:30:00".to_string();
    h.insert_job(&bg);

    let listed: Vec<Value> = h
        .invoke("list_jobs", json!({ "search": null }))
        .expect("list_jobs sollte gelingen");
    assert_eq!(listed.len(), 1);
    let bg_dto = &listed[0];

    assert_eq!(
        json!([
            bg_dto["estimated_total_usd"],
            bg_dto["comparison_label"],
            bg_dto["comparison_usd"],
            bg_dto["rows_usd"]
        ]),
        json!(["24", "Als Batch", "12.0", { "prompt-1": "24" }])
    );
    assert_eq!(
        json!([
            bg_dto["rows"][0]["secs"],
            bg_dto["rows"][0]["finish_notice"]["hint"]
        ]),
        json!([45, null])
    );
    assert_eq!(
        json!([
            bg_dto["rows"][1]["error"],
            bg_dto["rows"][1]["finish_notice"]["hint"]
        ]),
        json!(["Blockiert", null])
    );
    assert!(
        bg_dto["rows"][1]["finish_notice"]["warning"]
            .as_str()
            .unwrap()
            .contains("SAFETY")
    );
}

#[test]
fn list_jobs_omits_costs_for_unknown_model_empty_rows_and_openai_comparison() {
    let h = Harness::new();

    let mut unknown_row = detailed_row("prompt-1", "STOP", 100, 50, None, None);
    unknown_row.model = "unbekanntes-modell".to_string();
    let mut unknown = sample_job(
        "batches/unknown-model",
        JobStatus::Succeeded,
        vec![unknown_row],
    );
    unknown.model = "unbekanntes-modell".to_string();
    h.insert_job(&unknown);

    let empty = sample_job("batches/empty-rows", JobStatus::Running, Vec::new());
    h.insert_job(&empty);

    let mut openai_row = detailed_row("prompt-1", "MAX_TOKENS", 100_000, 50_000, None, Some(7));
    openai_row.model = "gpt-6.3-astra".to_string();
    let mut openai = sample_job("batches/openai-1", JobStatus::Succeeded, vec![openai_row]);
    openai.provider = Provider::OpenAi;
    openai.model = "gpt-6.3-astra".to_string();
    h.insert_job(&openai);

    let listed: Vec<Value> = h
        .invoke("list_jobs", json!({ "search": null }))
        .expect("list_jobs sollte gelingen");
    let find = |name: &str| listed.iter().find(|j| j["name"] == name).unwrap();

    assert_no_cost_breakdown(find("batches/unknown-model"));

    let empty_dto = find("batches/empty-rows");
    assert_no_cost_breakdown(empty_dto);
    assert_eq!(empty_dto["rows"], json!([]));

    let openai_dto = find("batches/openai-1");
    assert!(openai_dto["estimated_total_usd"].is_string());
    assert!(openai_dto["rows_usd"]["prompt-1"].is_string());
    assert_eq!(
        json!([
            openai_dto["comparison_label"],
            openai_dto["comparison_usd"],
            openai_dto["rows"][0]["finish_notice"]["hint"]
        ]),
        json!([null, null, null])
    );
}

#[test]
fn list_models_exposes_default_effort_only_for_gemini_4_carbon() {
    let h = Harness::new();

    for provider in ["gemini", "openai", "claude"] {
        let models: Vec<Value> = h
            .invoke("list_models", json!({ "provider": provider }))
            .expect("list_models sollte gelingen");
        assert!(!models.is_empty(), "Modelle für {provider} erwartet");

        for model in models {
            let name = model["name"].as_str().unwrap();
            let expected = if name == "gemini-4-carbon" {
                json!("high")
            } else {
                Value::Null
            };
            assert_eq!(
                model["default_effort"], expected,
                "Unerwartetes default_effort für {provider}/{name}"
            );
        }
    }
}

#[test]
fn read_artifact_preview_serves_images_and_pdfs_and_blocks_traversal_and_office() {
    let h = Harness::new();
    let png = h
        .artifacts
        .save_artifact("batches/art-1", "prompt-1", "id-png", "plot.png", b"PNG")
        .unwrap();
    let svg = h
        .artifacts
        .save_artifact(
            "batches/art-1",
            "prompt-1",
            "id-svg",
            "graph.svg",
            b"<svg></svg>",
        )
        .unwrap();
    let pdf = h
        .artifacts
        .save_artifact(
            "batches/art-1",
            "prompt-1",
            "id-pdf",
            "doc.pdf",
            b"%PDF-1.7",
        )
        .unwrap();
    let xlsx = h
        .artifacts
        .save_artifact("batches/art-1", "prompt-1", "id-xlsx", "tab.xlsx", b"PK")
        .unwrap();

    let outside = h._tmp.path().join("outside-secret.png");
    fs::write(&outside, b"SECRET").unwrap();
    let traversal = RowFile {
        id: "id-evil".to_string(),
        name: Some("evil.png".to_string()),
        path: Some("../outside-secret.png".to_string()),
        size: Some(6),
        error: None,
    };

    let mut row = sample_row("prompt-1", "F", "A");
    row.files = vec![png, svg, pdf, xlsx, traversal];
    let job = sample_job("batches/art-1", JobStatus::Succeeded, vec![row]);
    h.insert_job(&job);

    let png_dto: ArtifactPreviewDto = h
        .invoke(
            "read_artifact_preview",
            json!({ "jobName": "batches/art-1", "rowKey": "prompt-1", "fileId": "id-png" }),
        )
        .expect("PNG-Vorschau sollte gelingen");
    assert_eq!(png_dto.kind, ArtifactKind::Image);
    assert_eq!(png_dto.mime_type, "image/png");
    assert_eq!(STANDARD.decode(png_dto.data_base64).unwrap(), b"PNG");

    let svg_dto: ArtifactPreviewDto = h
        .invoke(
            "read_artifact_preview",
            json!({ "jobName": "batches/art-1", "rowKey": "prompt-1", "fileId": "id-svg" }),
        )
        .expect("SVG-Vorschau sollte gelingen");
    assert_eq!(svg_dto.kind, ArtifactKind::Image);
    assert_eq!(svg_dto.mime_type, "image/svg+xml");

    let pdf_dto: ArtifactPreviewDto = h
        .invoke(
            "read_artifact_preview",
            json!({ "jobName": "batches/art-1", "rowKey": "prompt-1", "fileId": "id-pdf" }),
        )
        .expect("PDF-Vorschau sollte gelingen");
    assert_eq!(pdf_dto.kind, ArtifactKind::Pdf);
    assert_eq!(pdf_dto.mime_type, "application/pdf");
    assert_eq!(STANDARD.decode(pdf_dto.data_base64).unwrap(), b"%PDF-1.7");

    // Office, Traversal und unbekannte IDs ablehnen
    assert!(
        h.invoke::<ArtifactPreviewDto>(
            "read_artifact_preview",
            json!({ "jobName": "batches/art-1", "rowKey": "prompt-1", "fileId": "id-xlsx" }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<ArtifactPreviewDto>(
            "read_artifact_preview",
            json!({ "jobName": "batches/art-1", "rowKey": "prompt-1", "fileId": "id-evil" }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<ArtifactPreviewDto>(
            "read_artifact_preview",
            json!({ "jobName": "batches/art-1", "rowKey": "prompt-1", "fileId": "fehlt" }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<ArtifactPreviewDto>(
            "read_artifact_preview",
            json!({ "jobName": "batches/art-1", "rowKey": "prompt-99", "fileId": "id-png" }),
        )
        .is_err()
    );
}

fn seed_open_save_job(h: &Harness) -> (PathBuf, RowFile) {
    let docx = h
        .artifacts
        .save_artifact(
            "batches/art-2",
            "prompt-1",
            "id-docx",
            "bericht.docx",
            b"DOCX",
        )
        .unwrap();
    let pdf = h
        .artifacts
        .save_artifact("batches/art-2", "prompt-1", "id-pdf", "bericht.pdf", b"PDF")
        .unwrap();
    let canonical_docx = h.artifacts.resolve_artifact_file(&docx).unwrap();
    let outside = h._tmp.path().join("outside.pdf");
    fs::write(&outside, b"OUT").unwrap();

    let traversal = RowFile {
        id: "id-trav".to_string(),
        name: Some("outside.pdf".to_string()),
        path: Some("../outside.pdf".to_string()),
        size: Some(3),
        error: None,
    };
    let symlinked = h
        .artifacts
        .save_artifact("batches/art-2", "prompt-1", "id-sym", "link.pdf", b"TMP")
        .unwrap();
    #[cfg(unix)]
    {
        let sym_path = h.artifacts.resolve_artifact_file(&symlinked).unwrap();
        fs::remove_file(&sym_path).unwrap();
        std::os::unix::fs::symlink(&outside, &sym_path).unwrap();
    }

    let mut row = sample_row("prompt-1", "F", "A");
    row.files = vec![docx, pdf, traversal.clone(), symlinked];
    h.insert_job(&sample_job(
        "batches/art-2",
        JobStatus::Succeeded,
        vec![row],
    ));
    (canonical_docx, traversal)
}

#[test]
fn open_artifact_validates_paths_and_invokes_opener() {
    let h = Harness::new();
    let (canonical_docx, _traversal) = seed_open_save_job(&h);

    h.invoke::<()>(
        "open_artifact",
        json!({ "jobName": "batches/art-2", "rowKey": "prompt-1", "fileId": "id-docx" }),
    )
    .expect("open_artifact für docx sollte gelingen");
    assert_eq!(h.opener_state.lock().unwrap().opened, vec![canonical_docx]);

    // Traversal und Symlink werden abgelehnt, ohne den Opener aufzurufen
    assert!(
        h.invoke::<()>(
            "open_artifact",
            json!({ "jobName": "batches/art-2", "rowKey": "prompt-1", "fileId": "id-trav" }),
        )
        .is_err()
    );
    #[cfg(unix)]
    assert!(
        h.invoke::<()>(
            "open_artifact",
            json!({ "jobName": "batches/art-2", "rowKey": "prompt-1", "fileId": "id-sym" }),
        )
        .is_err()
    );
    assert_eq!(h.opener_state.lock().unwrap().opened.len(), 1);

    // Fehler des Openers wird weitergereicht
    h.opener_state.lock().unwrap().fail_with = Some("xdg-open fehlt".to_string());
    let open_err = h
        .invoke::<()>(
            "open_artifact",
            json!({ "jobName": "batches/art-2", "rowKey": "prompt-1", "fileId": "id-pdf" }),
        )
        .unwrap_err();
    assert!(open_err.contains("xdg-open fehlt"));
}

#[test]
fn save_artifact_as_copies_atomically_and_rejects_invalid_targets() {
    let h = Harness::new();
    let (canonical_docx, _traversal) = seed_open_save_job(&h);

    let target = h._tmp.path().join("exports/kopie.docx");
    let copied: u64 = h
        .invoke(
            "save_artifact_as",
            json!({
                "jobName": "batches/art-2",
                "rowKey": "prompt-1",
                "fileId": "id-docx",
                "targetPath": target.display().to_string(),
            }),
        )
        .expect("save_artifact_as sollte gelingen");
    assert_eq!(copied, 4);
    assert_eq!(fs::read(&target).unwrap(), b"DOCX");

    assert!(
        h.invoke::<u64>(
            "save_artifact_as",
            json!({
                "jobName": "batches/art-2",
                "rowKey": "prompt-1",
                "fileId": "id-docx",
                "targetPath": "   ",
            }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<u64>(
            "save_artifact_as",
            json!({
                "jobName": "batches/art-2",
                "rowKey": "prompt-1",
                "fileId": "id-docx",
                "targetPath": canonical_docx.display().to_string(),
            }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<u64>(
            "save_artifact_as",
            json!({
                "jobName": "batches/art-2",
                "rowKey": "prompt-1",
                "fileId": "id-trav",
                "targetPath": h._tmp.path().join("leak.pdf").display().to_string(),
            }),
        )
        .is_err()
    );
}

#[test]
fn export_job_markdown_writes_report_and_reflects_updated_file_stem() {
    let h = Harness::new();
    let job = sample_job(
        "batches/exp-1",
        JobStatus::Succeeded,
        vec![sample_row("prompt-1", "Erste Frage", "Ergebnis-Inhalt")],
    );
    h.insert_job(&job);

    // Sonderzeichen, Slashes und reine Punktnamen aktualisieren file_stem sofort (#21)
    let special: Value = h
        .invoke(
            "update_job_details",
            json!({
                "name": "batches/exp-1",
                "label": "Bericht \"A/B\": Q4?",
                "description": "Export-Test",
            }),
        )
        .expect("Umbenennen mit Sonderzeichen sollte gelingen");
    assert_eq!(special["file_stem"], "Bericht -A-B- Q4");

    let target = h._tmp.path().join("exports/bericht.md");
    let written: u64 = h
        .invoke(
            "export_job_markdown",
            json!({
                "name": "batches/exp-1",
                "targetPath": target.display().to_string(),
            }),
        )
        .expect("export_job_markdown sollte gelingen");
    assert!(written > 0);
    let content = fs::read_to_string(&target).unwrap();
    assert!(content.starts_with("# Bericht \"A/B\": Q4?\n"));
    assert!(content.contains("Export-Test"));
    assert!(content.contains("Ergebnis-Inhalt"));
    assert!(content.contains("## Token- und Kostenzusammenfassung"));

    let dots: Value = h
        .invoke(
            "update_job_details",
            json!({ "name": "batches/exp-1", "label": "...", "description": "" }),
        )
        .expect("Punktname sollte gespeichert werden");
    assert_eq!(dots["file_stem"], "ergebnisse");

    let slashes: Value = h
        .invoke(
            "update_job_details",
            json!({ "name": "batches/exp-1", "label": "///", "description": "" }),
        )
        .expect("Slash-Name sollte gespeichert werden");
    assert_eq!(slashes["file_stem"], "ergebnisse");

    assert!(
        h.invoke::<u64>(
            "export_job_markdown",
            json!({ "name": "batches/exp-1", "targetPath": "" }),
        )
        .is_err()
    );
    assert!(
        h.invoke::<u64>(
            "export_job_markdown",
            json!({ "name": "batches/fehlt", "targetPath": target.display().to_string() }),
        )
        .is_err()
    );
}

#[test]
fn list_jobs_serializes_request_details_numerical_rows_and_raw_usage() {
    let h = Harness::new();
    let raw_claude = json!({
        "input_tokens": 500,
        "cache_creation": {
            "ephemeral_5m_input_tokens": 25,
            "ephemeral_1h_input_tokens": 120
        }
    });
    let mut r1 = detailed_row("prompt-1", "STOP", 500, 120, None, None);
    r1.usage.raw = raw_claude.clone();
    let mut r2 = detailed_row("prompt-2", "STOP", 200, 80, None, None);
    r2.usage.raw = json!({});
    let r10 = detailed_row("prompt-10", "STOP", 100, 40, None, None);

    let mut job = sample_job("batches/detail-26", JobStatus::Succeeded, vec![r10, r2, r1]);
    job.provider = Provider::Claude;
    job.model = "claude-sonnet-5-5".to_string();
    job.system = "Systemanweisung für Cache-Test.".to_string();
    job.files = vec!["zweite.pdf".to_string(), "erste.csv".to_string()];
    job.prompts = BTreeMap::from([
        ("prompt-10".to_string(), "Frage 10".to_string()),
        ("prompt-2".to_string(), "Frage 2".to_string()),
        ("prompt-1".to_string(), "Frage 1".to_string()),
    ]);
    h.insert_job(&job);

    let listed: Vec<Value> = h
        .invoke("list_jobs", json!({ "search": null }))
        .expect("list_jobs sollte gelingen");
    assert_eq!(listed.len(), 1);
    let dto = &listed[0];
    assert_eq!(dto["system"], "Systemanweisung für Cache-Test.");
    assert_eq!(dto["files"], json!(["zweite.pdf", "erste.csv"]));
    assert_eq!(dto["prompts"]["prompt-1"], "Frage 1");
    assert_eq!(dto["prompts"]["prompt-2"], "Frage 2");
    assert_eq!(dto["prompts"]["prompt-10"], "Frage 10");

    let rows = dto["rows"].as_array().expect("rows-Array");
    let keys: Vec<&str> = rows.iter().filter_map(|r| r["key"].as_str()).collect();
    assert_eq!(keys, vec!["prompt-1", "prompt-2", "prompt-10"]);
    assert_eq!(rows[0]["usage"]["raw"], raw_claude);
    assert_eq!(rows[1]["usage"]["raw"], json!({}));
    assert!(rows[2]["usage"]["raw"].is_null());
}

#[test]
fn live_chat_ipc_streams_persists_thinking_and_gets_job() {
    let h = Harness::new();
    let req = SendLiveChatRequest {
        session_id: None,
        provider: Provider::Gemini,
        model: "gemini-4-carbon".to_string(),
        label: "IPC Live-Chat".to_string(),
        system: "Kurz".to_string(),
        file_paths: Vec::new(),
        think: "high".to_string(),
        max_out: 4096,
        cache: false,
        code: false,
        seed_turns: Vec::new(),
        prompt: "Hallo Live-Chat".to_string(),
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    };
    let started: StartedLiveChatTurn = h
        .invoke("send_live_chat_message", json!({ "request": req }))
        .expect("send_live_chat_message sollte gelingen");
    assert!(started.session_id.starts_with("live/"));
    assert_eq!(started.row_key, "prompt-1");

    let completed = h.wait_until(Duration::from_secs(3), || {
        h.live_events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::Completed { .. }))
    });
    assert!(completed, "LiveChatEvent::Completed fehlt");

    let dto: Value = h
        .invoke("get_job", json!({ "name": started.session_id }))
        .expect("get_job sollte gelingen");
    assert_eq!(dto["mode"], "live_chat");
    assert_eq!(dto["rows"][0]["text"], "Streaming-Antwort");
    assert_eq!(dto["rows"][0]["thinking"], "Überlege…");
    assert_eq!(h.live_state.lock().unwrap().requests.len(), 1);
    // thought-Signaturen bleiben im Backend: weder DTO noch Event enthalten sie …
    assert!(!dto.to_string().contains("ipc-signatur"));
    assert!(h.live_events.lock().unwrap().iter().all(
        |ev| !matches!(ev, LiveChatEvent::Completed { row, .. } if !row.replay_steps.is_empty())
    ));

    // … gehen aber in der Folgerunde unverändert aus SQLite an den Anbieter zurück.
    let follow_up = SendLiveChatRequest {
        session_id: Some(started.session_id.clone()),
        prompt: "Und weiter?".to_string(),
        ..req
    };
    let sent = h.wait_until(Duration::from_secs(3), || {
        h.invoke::<StartedLiveChatTurn>("send_live_chat_message", json!({ "request": follow_up }))
            .is_ok()
    });
    assert!(sent, "Folgerunde nicht gestartet");
    let streamed = h.wait_until(Duration::from_secs(3), || {
        h.live_state.lock().unwrap().requests.len() == 2
    });
    assert!(streamed, "Folgerunde nicht an den Anbieter gesendet");
    let history = h.live_state.lock().unwrap().requests[1].messages.clone();
    assert_eq!(history[1].replay_steps[0]["signature"], "ipc-signatur");
}

#[test]
fn live_chat_ipc_cancels_stream_and_prepares_seed_from_batch_row() {
    let h = Harness::new();
    let notify = Arc::new(tokio::sync::Notify::new());
    {
        let mut live = h.live_state.lock().unwrap();
        live.hang = true;
        live.sent_partial = Some(Arc::clone(&notify));
    }

    let req = SendLiveChatRequest {
        session_id: None,
        provider: Provider::Claude,
        model: "claude-sonnet-5-5".to_string(),
        label: "Cancel IPC".to_string(),
        system: String::new(),
        file_paths: Vec::new(),
        think: "Standard".to_string(),
        max_out: 4096,
        cache: false,
        code: false,
        seed_turns: Vec::new(),
        prompt: "Stopp mich".to_string(),
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    };
    let started: StartedLiveChatTurn = h
        .invoke("send_live_chat_message", json!({ "request": req }))
        .expect("Start sollte gelingen");
    let got_delta = h.wait_until(Duration::from_secs(3), || {
        h.live_events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::TextDelta { .. }))
    });
    assert!(got_delta, "TextDelta vor Abbruch erwartet");

    let cancelled: bool = h
        .invoke(
            "cancel_live_chat",
            json!({ "sessionId": started.session_id }),
        )
        .expect("cancel_live_chat sollte gelingen");
    assert!(cancelled);
    let saw_cancelled = h.wait_until(Duration::from_secs(3), || {
        h.live_events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::Cancelled { .. }))
    });
    assert!(saw_cancelled, "Cancelled-Event fehlt");
    let dto: Value = h
        .invoke("get_job", json!({ "name": started.session_id }))
        .unwrap();
    assert_eq!(dto["status"], "cancelled");
    assert_eq!(dto["rows"][0]["finish"], "CANCELLED");

    // Seed aus Batch-Antwort + Fehler bei leerer Antwort.
    let batch = sample_job(
        "batches/seed-1",
        JobStatus::Succeeded,
        vec![
            sample_row("prompt-1", "Frage 1", "Gute Antwort"),
            sample_row("prompt-2", "Frage 2", "  "),
        ],
    );
    h.insert_job(&batch);
    let seed: LiveChatSeed = h
        .invoke(
            "prepare_live_chat_from_row",
            json!({ "name": "batches/seed-1", "rowKey": "prompt-1" }),
        )
        .expect("Seed sollte gelingen");
    assert_eq!(seed.turns.len(), 1);
    assert_eq!(seed.turns[0].text, "Gute Antwort");
    assert!(
        h.invoke::<LiveChatSeed>(
            "prepare_live_chat_from_row",
            json!({ "name": "batches/seed-1", "rowKey": "prompt-2" }),
        )
        .is_err()
    );
}

fn retry_req(session_id: &str, model: &str, think: &str, max_out: u32) -> RetryLiveChatRequest {
    RetryLiveChatRequest {
        session_id: session_id.to_string(),
        provider: Provider::Gemini,
        model: model.to_string(),
        system: "Kurz".to_string(),
        file_paths: Vec::new(),
        think: think.to_string(),
        max_out,
        cache: false,
        code: false,
    }
}

#[test]
fn live_chat_ipc_auto_names_and_retries_last_turn() {
    let h = Harness::new();
    let namer_state = Arc::new(Mutex::new(FakeNamerState::default()));
    namer_state
        .lock()
        .unwrap()
        .results
        .push_back(Ok("IPC Auto-Titel".to_string()));
    *h.live_factory.namer.lock().unwrap() = Some(Arc::new(FakeNamer {
        state: Arc::clone(&namer_state),
    }));

    let req = SendLiveChatRequest {
        session_id: None,
        provider: Provider::Gemini,
        model: "gemini-4-carbon".to_string(),
        label: String::new(),
        system: "Kurz".to_string(),
        file_paths: Vec::new(),
        think: "high".to_string(),
        max_out: 4096,
        cache: false,
        code: false,
        seed_turns: Vec::new(),
        prompt: "Erkläre IPC".to_string(),
        auto_name: true,
        name_model: "gemini-3.5-flash-lite".to_string(),
        name_think: "low".to_string(),
    };
    let started: StartedLiveChatTurn = h
        .invoke("send_live_chat_message", json!({ "request": req }))
        .expect("send_live_chat_message mit Auto-Naming sollte gelingen");

    let named = h.wait_until(Duration::from_secs(3), || {
        h.events.lock().unwrap().iter().any(|ev| {
            matches!(
                ev,
                JobEvent::LabelChosen { name, label, generated: true, warning: None, .. }
                    if name == &started.session_id && label == "IPC Auto-Titel"
            )
        })
    });
    assert!(named, "JobEvent::LabelChosen für Live-Chat fehlt");
    let completed = h.wait_until(Duration::from_secs(3), || {
        h.live_events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::Completed { .. }))
    });
    assert!(completed, "LiveChatEvent::Completed fehlt");

    let dto: Value = h
        .invoke("get_job", json!({ "name": started.session_id }))
        .unwrap();
    assert_eq!(dto["label"], "IPC Auto-Titel");

    // Retry ersetzt die letzte Runde mit neuer Antwort.
    h.live_events.lock().unwrap().clear();
    h.live_state.lock().unwrap().reply_text = Some("Neu generierte IPC-Antwort".to_string());
    let retried: StartedLiveChatTurn = h
        .invoke(
            "retry_live_chat_turn",
            json!({
                "request": retry_req(&started.session_id, "gemini-4-neon", "medium", 8192)
            }),
        )
        .expect("retry_live_chat_turn sollte gelingen");
    assert_eq!(retried.row_key, "prompt-1");

    let retry_done = h.wait_until(Duration::from_secs(3), || {
        h.live_events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::Completed { .. }))
    });
    assert!(retry_done, "Completed-Event nach Retry fehlt");

    let updated: Value = h
        .invoke("get_job", json!({ "name": started.session_id }))
        .unwrap();
    assert_eq!(updated["rows"].as_array().unwrap().len(), 1);
    assert_eq!(updated["rows"][0]["text"], "Neu generierte IPC-Antwort");

    // Ungültige Retry-Anfrage wird abgewiesen.
    assert!(
        h.invoke::<StartedLiveChatTurn>(
            "retry_live_chat_turn",
            json!({
                "request": retry_req("live/fehlt", "gemini-4-carbon", "Standard", 4096)
            }),
        )
        .is_err()
    );
}

#[test]
fn live_chat_ipc_persists_cache_code_and_serves_generated_artifacts() {
    let h = Harness::new();
    let png_bytes = b"\x89PNG\r\n\x1a\nipc-chart".to_vec();
    h.live_state.lock().unwrap().artifact_payload = Some((
        "file_ipc_png".to_string(),
        "chart.png".to_string(),
        png_bytes.clone(),
    ));

    let req = SendLiveChatRequest {
        session_id: None,
        provider: Provider::Claude,
        model: "claude-sonnet-5-5".to_string(),
        label: "Artefakt-Chat".to_string(),
        system: "Kurz".to_string(),
        file_paths: Vec::new(),
        think: "medium".to_string(),
        max_out: 4096,
        cache: true,
        code: true,
        seed_turns: Vec::new(),
        prompt: "Erstelle Diagramm".to_string(),
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    };
    let started: StartedLiveChatTurn = h
        .invoke("send_live_chat_message", json!({ "request": req }))
        .expect("send_live_chat_message mit Artefakt sollte gelingen");

    let completed = h.wait_until(Duration::from_secs(3), || {
        h.live_events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, LiveChatEvent::Completed { .. }))
    });
    assert!(completed, "LiveChatEvent::Completed fehlt");

    let dto: Value = h
        .invoke("get_job", json!({ "name": started.session_id }))
        .unwrap();
    assert_eq!(dto["cache"], true);
    assert_eq!(dto["code"], true);
    assert_eq!(dto["rows"][0]["files"][0]["id"], "file_ipc_png");
    assert_eq!(dto["rows"][0]["files"][0]["name"], "chart.png");

    let preview: Value = h
        .invoke(
            "read_artifact_preview",
            json!({
                "jobName": started.session_id,
                "rowKey": started.row_key,
                "fileId": "file_ipc_png",
            }),
        )
        .expect("read_artifact_preview sollte Artefakt aus Live-Chat liefern");
    assert_eq!(preview["name"], "chart.png");
    assert_eq!(preview["mime_type"], "image/png");
    assert_eq!(
        preview["data_base64"],
        base64::engine::general_purpose::STANDARD.encode(&png_bytes)
    );

    h.invoke::<()>(
        "open_artifact",
        json!({
            "jobName": started.session_id,
            "rowKey": started.row_key,
            "fileId": "file_ipc_png",
        }),
    )
    .expect("open_artifact sollte funktionieren");
    assert_eq!(h.opener_state.lock().unwrap().opened.len(), 1);

    let dest = h._tmp.path().join("saved-chart.png");
    let written: u64 = h
        .invoke(
            "save_artifact_as",
            json!({
                "jobName": started.session_id,
                "rowKey": started.row_key,
                "fileId": "file_ipc_png",
                "targetPath": dest.display().to_string(),
            }),
        )
        .expect("save_artifact_as sollte funktionieren");
    assert_eq!(written, png_bytes.len() as u64);
    assert_eq!(fs::read(&dest).unwrap(), png_bytes);
}

fn seed_retry_artifact_job(h: &Harness) -> (RowFile, RowFile) {
    let sibling = h
        .artifacts
        .save_artifact("live/cl-ipc", "prompt-1", "f_sib", "sib.txt", b"sib")
        .unwrap();
    let cached_on_disk = h
        .artifacts
        .save_artifact("live/cl-ipc", "prompt-1", "f_cached", "disk.pdf", b"%PDF")
        .unwrap();

    let mut row = sample_row("prompt-1", "Frage", "Unverändert");
    row.files = vec![
        RowFile {
            id: "f_ok".to_string(),
            name: Some("plot.png".to_string()),
            path: None,
            size: None,
            error: Some("HTTP 500".to_string()),
        },
        sibling.clone(),
        RowFile {
            id: "f_cached".to_string(),
            name: Some("disk.pdf".to_string()),
            path: None,
            size: None,
            error: Some("Alt".to_string()),
        },
        RowFile {
            id: "f_err".to_string(),
            name: Some("fail.xlsx".to_string()),
            path: None,
            size: None,
            error: Some("Vorher".to_string()),
        },
    ];
    let mut job = sample_job("live/cl-ipc", JobStatus::Succeeded, vec![row]);
    job.provider = Provider::Claude;
    job.mode = ExecutionMode::LiveChat;
    h.insert_job(&job);
    h.insert_job(&sample_job(
        "live/gem-ipc",
        JobStatus::Succeeded,
        vec![sample_row("prompt-1", "F", "A")],
    ));
    (sibling, cached_on_disk)
}

fn assert_retry_artifact_reerror_and_validation(h: &Harness, sibling: &RowFile, secret: &str) {
    h.live_state
        .lock()
        .unwrap()
        .download_results
        .push_back(FakeDownloadOutcome::Return(Ok(RowFile {
            id: "f_err".to_string(),
            name: None,
            path: None,
            size: None,
            error: Some(format!("HTTP 500: boom {secret}")),
        })));
    let failed: RowFile = h
        .invoke(
            "retry_artifact_download",
            json!({ "jobName": "live/cl-ipc", "rowKey": "prompt-1", "fileId": "f_err" }),
        )
        .expect("Erneuter Fehler liefert aktualisiertes RowFile");
    assert_eq!(h.live_state.lock().unwrap().download_calls, 2);
    assert_eq!(failed.name.as_deref(), Some("fail.xlsx"));
    let masked = failed.error.as_deref().unwrap();
    assert!(masked.contains("HTTP 500") && !masked.contains(secret));

    *h.live_factory.fail_with.lock().unwrap() = Some(format!("Key ungültig {secret}"));
    let factory_err = h
        .invoke::<RowFile>(
            "retry_artifact_download",
            json!({ "jobName": "live/cl-ipc", "rowKey": "prompt-1", "fileId": "f_err" }),
        )
        .unwrap_err();
    assert!(!factory_err.contains(secret));

    let reloaded = h
        .store
        .lock()
        .unwrap()
        .get_job("live/cl-ipc")
        .unwrap()
        .unwrap();
    assert_eq!(reloaded.rows[0].text, "Unverändert");
    let files = &reloaded.rows[0].files;
    assert_eq!(files.iter().find(|f| f.id == "f_sib"), Some(sibling));
    let stored_err = files
        .iter()
        .find(|f| f.id == "f_err")
        .and_then(|f| f.error.as_deref())
        .unwrap();
    assert!(stored_err.contains("HTTP 500") && !stored_err.contains(secret));
    for job in ["live/gem-ipc", "live/fehlt"] {
        assert!(
            h.invoke::<RowFile>(
                "retry_artifact_download",
                json!({ "jobName": job, "rowKey": "prompt-1", "fileId": "x" })
            )
            .is_err()
        );
    }
}

#[test]
fn retry_artifact_download_ipc_covers_success_reerror_masking_cache_hit_and_validation() {
    let h = Harness::new();
    let secret = "sk-ant-IpcSecret1234567890";
    let png_bytes = b"\x89PNG\r\n\x1a\nipc-retry".to_vec();
    let (sibling, cached_on_disk) = seed_retry_artifact_job(&h);

    // Cache-Hit (f_cached liegt schon lokal vor): 0 Provider-Aufrufe!
    let cached_res: RowFile = h
        .invoke(
            "retry_artifact_download",
            json!({ "jobName": "live/cl-ipc", "rowKey": "prompt-1", "fileId": "f_cached" }),
        )
        .expect("Cache-Hit sollte gelingen");
    assert_eq!(cached_res, cached_on_disk);
    assert_eq!(h.live_state.lock().unwrap().download_calls, 0);

    // Erfolg + sofortige Vorschau + unveränderte Geschwister-Datei
    h.live_state
        .lock()
        .unwrap()
        .download_results
        .push_back(FakeDownloadOutcome::Save {
            name: "plot.png".to_string(),
            bytes: png_bytes.clone(),
        });
    let retried: RowFile = h
        .invoke(
            "retry_artifact_download",
            json!({ "jobName": "live/cl-ipc", "rowKey": "prompt-1", "fileId": "f_ok" }),
        )
        .expect("Retry-Erfolg sollte gelingen");
    assert_eq!(h.live_state.lock().unwrap().download_calls, 1);
    assert_eq!(retried.name.as_deref(), Some("plot.png"));
    assert_eq!(retried.error, None);
    let preview: ArtifactPreviewDto = h
        .invoke(
            "read_artifact_preview",
            json!({ "jobName": "live/cl-ipc", "rowKey": "prompt-1", "fileId": "f_ok" }),
        )
        .expect("Vorschau direkt nach Retry");
    assert_eq!(preview.data_base64, STANDARD.encode(&png_bytes));
    assert!(h.events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        JobEvent::Updated { name, .. } if name == "live/cl-ipc"
    )));

    assert_retry_artifact_reerror_and_validation(&h, &sibling, secret);
}

#[test]
fn validate_files_ipc_respects_claude_code_execution_flag() {
    let h = Harness::new();
    let files = json!([
        "daten.csv",
        "umsatz.xlsx",
        "bericht.docx",
        "folien.pptx",
        "alt.doc",
        "alt.odt"
    ]);

    // Ohne codeExecution-Parameter -> abwärtskompatibel wie false
    let omitted: Vec<String> = h
        .invoke(
            "validate_files",
            json!({ "provider": "claude", "filenames": files }),
        )
        .expect("validate_files ohne Flag");
    assert_eq!(omitted.len(), 5);

    let disabled: Vec<String> = h
        .invoke(
            "validate_files",
            json!({ "provider": "claude", "filenames": files, "codeExecution": false }),
        )
        .expect("validate_files mit false");
    assert_eq!(disabled.len(), 5);

    let enabled: Vec<String> = h
        .invoke(
            "validate_files",
            json!({ "provider": "claude", "filenames": files, "codeExecution": true }),
        )
        .expect("validate_files mit true");
    assert_eq!(enabled.len(), 2);
    assert!(enabled[0].contains("alt.doc"));
    assert!(enabled[1].contains("alt.odt"));
}

#[test]
fn drive_ipc_commands_lifecycle_and_import_into_start_pipeline() {
    let h = Harness::new();

    // Ohne credentials.json bleibt drive_connect gesperrt, Rest der App nutzbar
    let initial: DriveStatus = h.invoke("drive_status", json!({})).unwrap();
    assert!(!initial.credentials_configured);
    assert!(h.invoke::<DriveStatus>("drive_connect", json!({})).is_err());

    // credentials.json installieren -> verbinden -> Liste -> Import -> Disconnect
    let installed: DriveStatus = h
        .invoke(
            "drive_install_credentials",
            json!({ "sourcePath": "/tmp/credentials.json" }),
        )
        .unwrap();
    assert!(installed.credentials_configured);
    assert!(
        h.invoke::<DriveStatus>("drive_install_credentials", json!({ "sourcePath": "   " }))
            .is_err()
    );

    let connected: DriveStatus = h.invoke("drive_connect", json!({})).unwrap();
    assert!(connected.connected);

    let imported_pdf = h._tmp.path().join("drive-report.pdf");
    fs::write(&imported_pdf, b"%PDF-1.7").unwrap();
    {
        let mut guard = h.drive_state.lock().unwrap();
        guard.files.push(DriveFileItem {
            id: "1DriveTestId1234".to_string(),
            name: "Drive-Bericht.pdf".to_string(),
            mime_type: MIME_PDF.to_string(),
            kind: DriveItemKind::Pdf,
            modified_time: Some("2026-12-27T10:00:00Z".to_string()),
            size: Some(8),
            will_export_as_pdf: false,
        });
        guard.import_result = DriveImportBatchResult {
            imported: vec![DriveImportResult {
                file_id: "1DriveTestId1234".to_string(),
                name: "drive-report.pdf".to_string(),
                local_path: imported_pdf.display().to_string(),
                mime_type: MIME_PDF.to_string(),
                exported_as_pdf: false,
                size: 8,
            }],
            errors: Vec::new(),
        };
    }

    let list: Vec<DriveFileItem> = h
        .invoke("drive_list_files", json!({ "search": null }))
        .unwrap();
    assert_eq!(list.len(), 1);
    let batch: DriveImportBatchResult = h
        .invoke(
            "drive_import_files",
            json!({ "refs": ["1DriveTestId1234"] }),
        )
        .unwrap();
    assert_eq!(batch.imported.len(), 1);

    let mut req = base_start_request();
    req.file_paths = vec![batch.imported[0].local_path.clone()];
    let placeholder: String = h.invoke("start_job", json!({ "request": req })).unwrap();
    assert!(placeholder.starts_with("lokal/"));

    let disconnected: DriveStatus = h.invoke("drive_disconnect", json!({})).unwrap();
    assert!(!disconnected.connected);
}

#[test]
fn drive_setup_wizard_commands_handle_pair_json_discovery_remove_and_setup_pages() {
    let h = Harness::new();
    {
        let mut guard = h.drive_state.lock().unwrap();
        guard.status.embedded_credentials_available = true;
        guard.status.credentials_configured = true;
        guard.status.credentials_source = DriveCredentialsSource::Embedded;
        guard.candidates.push(DriveCredentialCandidate {
            path: "/tmp/client_secret_demo.json".to_string(),
            file_name: "client_secret_demo.json".to_string(),
            source_label: "Downloads".to_string(),
            client_id_preview: "1234567890…usercontent.com".to_string(),
            project_id: Some("demo-proj".to_string()),
            modified_secs: Some(1_700_000_000),
        });
    }

    let discovered: Vec<DriveCredentialCandidate> =
        h.invoke("drive_discover_credentials", json!({})).unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].source_label, "Downloads");

    assert!(
        h.invoke::<DriveStatus>(
            "drive_install_credentials_json",
            json!({ "rawJson": "   " })
        )
        .is_err()
    );
    let from_json: DriveStatus = h
        .invoke(
            "drive_install_credentials_json",
            json!({
                "rawJson": r#"{"installed":{"client_id":"cid.apps.googleusercontent.com","client_secret":"GOCSPX-Secret123"}}"#
            }),
        )
        .unwrap();
    assert_eq!(from_json.credentials_source, DriveCredentialsSource::File);
    assert!(from_json.custom_credentials_present);

    let from_pair: DriveStatus = h
        .invoke(
            "drive_install_credentials_pair",
            json!({
                "clientId": "pair-cid.apps.googleusercontent.com",
                "clientSecret": "GOCSPX-PairSecret123",
                "projectId": "pair-proj"
            }),
        )
        .unwrap();
    assert_eq!(from_pair.credentials_source, DriveCredentialsSource::File);

    let reverted: DriveStatus = h.invoke("drive_remove_credentials", json!({})).unwrap();
    assert_eq!(
        reverted.credentials_source,
        DriveCredentialsSource::Embedded
    );
    assert!(!reverted.custom_credentials_present);
    assert!(reverted.credentials_configured);

    let _: () = h
        .invoke(
            "drive_open_setup_page",
            json!({ "page": "auth_platform_clients" }),
        )
        .unwrap();
    assert_eq!(
        h.drive_state.lock().unwrap().opened_pages,
        vec![DriveSetupPage::AuthPlatformClients]
    );
}

#[test]
fn focus_main_window_and_finished_job_event_work_over_ipc() {
    let h = Harness::new();
    let _: () = h.invoke("focus_main_window", json!({})).unwrap();

    let mut running = sample_job("batches/notify-1", JobStatus::Running, Vec::new());
    running.label = "Wichtiger Report".to_string();
    running.mode = ExecutionMode::Background;
    h.insert_job(&running);

    h.provider_state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(BatchPollResult {
            status: JobStatus::Succeeded,
            provider_state: "JOB_STATE_SUCCEEDED".to_string(),
            rows: None,
            error: None,
            api_model: None,
        }));

    let _: () = h
        .invoke("poll_job_now", json!({ "name": "batches/notify-1" }))
        .unwrap();
    let _: () = h
        .invoke("poll_job_now", json!({ "name": "batches/notify-1" }))
        .unwrap();

    let finished: Vec<JobEvent> = h
        .events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, JobEvent::Finished { .. }))
        .cloned()
        .collect();
    assert_eq!(
        finished,
        vec![JobEvent::Finished {
            name: "batches/notify-1".to_string(),
            label: "Wichtiger Report".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Background,
            status: JobStatus::Succeeded,
        }]
    );
}

#[test]
fn set_and_delete_api_key_invalidate_cached_job_runner_provider() {
    let h = Harness::new();
    let running = sample_job("batches/cache-1", JobStatus::Running, Vec::new());
    h.insert_job(&running);

    h.invoke::<()>("poll_job_now", json!({ "name": "batches/cache-1" }))
        .expect("erster Poll sollte gelingen");
    h.invoke::<()>("poll_job_now", json!({ "name": "batches/cache-1" }))
        .expect("zweiter Poll sollte gelingen");
    assert_eq!(h.factory.create_calls(Provider::Gemini), 1);

    // Fehlerhaftes Speichern (leerer Key) invalidiert den funktionierenden Cache nicht.
    assert!(
        h.invoke::<()>(
            "set_api_key",
            json!({ "provider": "gemini", "value": "   " }),
        )
        .is_err()
    );
    h.invoke::<()>("poll_job_now", json!({ "name": "batches/cache-1" }))
        .expect("Poll nach ungültigem set_api_key sollte Cache behalten");
    assert_eq!(h.factory.create_calls(Provider::Gemini), 1);

    // Änderung eines anderen Anbieters lässt den Gemini-Cache unangetastet.
    h.invoke::<()>(
        "set_api_key",
        json!({ "provider": "openai", "value": "oai-key" }),
    )
    .expect("set_api_key für OpenAI sollte gelingen");
    h.invoke::<()>("poll_job_now", json!({ "name": "batches/cache-1" }))
        .expect("Poll nach OpenAI-Key-Änderung sollte Gemini-Cache behalten");
    assert_eq!(h.factory.create_calls(Provider::Gemini), 1);

    // Erfolgreiches Speichern für Gemini invalidiert den Gemini-Cache (danach wieder gecacht).
    h.invoke::<()>(
        "set_api_key",
        json!({ "provider": "gemini", "value": "neues-geheimnis" }),
    )
    .expect("set_api_key für Gemini sollte gelingen");
    let statuses: Vec<KeyStatus> = h
        .invoke("get_api_key_statuses", json!({}))
        .expect("get_api_key_statuses sollte gelingen");
    let gemini_status = statuses
        .iter()
        .find(|s| s.provider == Provider::Gemini)
        .expect("Gemini-Status muss enthalten sein");
    assert!(gemini_status.configured);
    assert_eq!(gemini_status.source, Some(KeySource::Memory));

    h.invoke::<()>("poll_job_now", json!({ "name": "batches/cache-1" }))
        .expect("Poll nach Gemini-Key-Änderung sollte neu bauen");
    h.invoke::<()>("poll_job_now", json!({ "name": "batches/cache-1" }))
        .expect("weiterer Poll sollte neuen Client wiederverwenden");
    assert_eq!(h.factory.create_calls(Provider::Gemini), 2);

    // Löschen für Gemini verwirft den Cache ebenfalls.
    h.invoke::<()>("delete_api_key", json!({ "provider": "gemini" }))
        .expect("delete_api_key für Gemini sollte gelingen");
    h.invoke::<()>("poll_job_now", json!({ "name": "batches/cache-1" }))
        .expect("Poll nach delete_api_key sollte neu bauen");
    assert_eq!(h.factory.create_calls(Provider::Gemini), 3);
}

#[test]
fn app_info_returns_unified_app_version_and_runtime_mode() {
    let h = Harness::new();
    let info: Value = h
        .invoke("app_info", json!({}))
        .expect("app_info sollte gelingen");
    assert_eq!(
        info.get("version").and_then(Value::as_str),
        Some(aibui_core::APP_VERSION)
    );
    assert_eq!(
        info.get("runtime_mode").and_then(Value::as_str),
        Some("tauri")
    );
    assert!(
        info.get("config_dir")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    );
    assert!(
        info.get("db_file")
            .and_then(Value::as_str)
            .is_some_and(|s| s.ends_with(".sqlite"))
    );
}
