//! Offline-Integrationstests für `JobRunner`, `ProviderFactory`, Events und Übernahme.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use aibui_core::{
    ArtifactStore, AutoNameConfig, BatchJobHandle, BatchPollResult, BatchProvider,
    BatchStartRequest, CoreError, ExecutionMode, InMemorySecretStore, JobEntry, JobEvent,
    JobEventSink, JobNamer, JobRow, JobRunner, JobStatus, JobStore, LabelChoice, Provider,
    ProviderFactory, SecretStore, StartJobRequest, TokenUsage, UploadedFile, choose_label,
    continue_conversation, reuse_inputs,
};
use async_trait::async_trait;
use jiff::ZonedDateTime;
use tokio::sync::Notify;

#[derive(Default)]
struct FakeState {
    upload_error: Option<String>,
    start_error: Option<String>,
    poll_results: VecDeque<Result<BatchPollResult, CoreError>>,
    uploaded: Vec<String>,
    started_labels: Vec<String>,
    cancelled: Vec<String>,
    poll_calls: usize,
    poll_gate: Option<(Arc<Notify>, Arc<Notify>)>,
}

struct FakeBatchProvider {
    provider: Provider,
    state: Arc<Mutex<FakeState>>,
}

#[async_trait]
impl BatchProvider for FakeBatchProvider {
    fn provider(&self) -> Provider {
        self.provider
    }

    async fn upload_file(
        &self,
        filename: &str,
        _bytes: &[u8],
        mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(err) = guard.upload_error.clone() {
            return Err(CoreError::Provider {
                provider: "Gemini".to_string(),
                message: err,
            });
        }
        guard.uploaded.push(filename.to_string());
        Ok(UploadedFile {
            id: format!("files/{filename}"),
            original_name: filename.to_string(),
            mime_type: mime_type.to_string(),
            sha256: "abc".to_string(),
        })
    }

    async fn start_batch(&self, request: BatchStartRequest) -> Result<BatchJobHandle, CoreError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(err) = guard.start_error.clone() {
            return Err(CoreError::Provider {
                provider: "Gemini".to_string(),
                message: err,
            });
        }
        guard.started_labels.push(request.label.clone());
        let prompts = request
            .prompts
            .iter()
            .enumerate()
            .map(|(i, p)| (format!("prompt-{}", i + 1), p.clone()))
            .collect();
        Ok(BatchJobHandle::batch("batches/fake-1", prompts))
    }

    async fn poll_batch(&self, _handle: &BatchJobHandle) -> Result<BatchPollResult, CoreError> {
        let gate = {
            let mut guard = self.state.lock().unwrap();
            guard.poll_calls += 1;
            guard.poll_gate.clone()
        };
        if let Some((entered, release)) = gate {
            entered.notify_one();
            release.notified().await;
        }
        self.state
            .lock()
            .unwrap()
            .poll_results
            .pop_front()
            .unwrap_or_else(|| {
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
    result: Option<Result<String, CoreError>>,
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
        match guard.result.take() {
            Some(res) => res,
            None => Ok("Erzeugter Titel".to_string()),
        }
    }
}

struct FakeFactory {
    provider: Arc<FakeBatchProvider>,
    fail_with: Mutex<Option<String>>,
    namer: Mutex<Option<Arc<dyn JobNamer>>>,
    namer_error: Mutex<Option<String>>,
}

impl ProviderFactory for FakeFactory {
    fn create(&self, provider: Provider) -> Result<Arc<dyn BatchProvider>, CoreError> {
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
struct CollectingSink {
    events: Mutex<Vec<JobEvent>>,
}

impl JobEventSink for CollectingSink {
    fn emit(&self, event: JobEvent) {
        self.events.lock().unwrap().push(event);
    }
}

struct TestHarness {
    runner: Arc<JobRunner>,
    store: Arc<Mutex<JobStore>>,
    state: Arc<Mutex<FakeState>>,
    sink: Arc<CollectingSink>,
}

fn setup(store: JobStore, data_dir: &Path) -> TestHarness {
    let store = Arc::new(Mutex::new(store));
    let state = Arc::new(Mutex::new(FakeState::default()));
    let provider = Arc::new(FakeBatchProvider {
        provider: Provider::Gemini,
        state: Arc::clone(&state),
    });
    let factory = Arc::new(FakeFactory {
        provider,
        fail_with: Mutex::new(None),
        namer: Mutex::new(None),
        namer_error: Mutex::new(None),
    });
    let sink = Arc::new(CollectingSink::default());
    let runner = Arc::new(JobRunner::new(
        Arc::clone(&store),
        factory,
        Arc::clone(&sink) as Arc<dyn JobEventSink>,
        ArtifactStore::new(data_dir),
    ));
    TestHarness {
        runner,
        store,
        state,
        sink,
    }
}

fn setup_with_namer(
    store: JobStore,
    data_dir: &Path,
    namer: Option<Arc<dyn JobNamer>>,
    namer_error: Option<String>,
) -> TestHarness {
    let store = Arc::new(Mutex::new(store));
    let state = Arc::new(Mutex::new(FakeState::default()));
    let provider = Arc::new(FakeBatchProvider {
        provider: Provider::Gemini,
        state: Arc::clone(&state),
    });
    let factory = Arc::new(FakeFactory {
        provider,
        fail_with: Mutex::new(None),
        namer: Mutex::new(namer),
        namer_error: Mutex::new(namer_error),
    });
    let sink = Arc::new(CollectingSink::default());
    let runner = Arc::new(JobRunner::new(
        Arc::clone(&store),
        factory,
        Arc::clone(&sink) as Arc<dyn JobEventSink>,
        ArtifactStore::new(data_dir),
    ));
    TestHarness {
        runner,
        store,
        state,
        sink,
    }
}

fn sample_request(file_paths: Vec<String>) -> StartJobRequest {
    StartJobRequest {
        provider: Provider::Gemini,
        mode: ExecutionMode::Batch,
        model: "gemini-4-carbon".to_string(),
        label: "Integrationslauf".to_string(),
        file_paths,
        system: "Sei kurz".to_string(),
        prompts_text: "Hallo Welt\n---\nZweite Frage".to_string(),
        think: "Standard".to_string(),
        max_out: 32_768,
        cache: false,
        code: true,
        auto_name: false,
        name_model: String::new(),
        name_think: String::new(),
    }
}

fn succeeded_poll() -> BatchPollResult {
    BatchPollResult {
        status: JobStatus::Succeeded,
        provider_state: "JOB_STATE_SUCCEEDED".to_string(),
        rows: Some(vec![
            JobRow {
                key: "prompt-2".to_string(),
                prompt: "Zweite Frage".to_string(),
                text: "Antwort 2".to_string(),
                thinking: None,
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(5),
                files: Vec::new(),
                replay_steps: Vec::new(),
            },
            JobRow {
                key: "prompt-1".to_string(),
                prompt: "Hallo Welt".to_string(),
                text: "Antwort 1".to_string(),
                thinking: None,
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(3),
                files: Vec::new(),
                replay_steps: Vec::new(),
            },
        ]),
        error: None,
        api_model: Some("gemini-4-carbon-001".to_string()),
    }
}

#[tokio::test]
async fn starts_uploads_replaces_placeholder_and_persists_final_rows() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("dok.pdf");
    std::fs::write(&pdf, b"pdf-inhalt").unwrap();

    let TestHarness {
        runner,
        store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let started = runner
        .start(sample_request(vec![pdf.display().to_string()]))
        .await
        .unwrap();
    let placeholder = started.placeholder.clone();
    assert!(placeholder.starts_with("lokal/"));

    // Während Submitting ist Löschen gesperrt.
    assert!(runner.delete_job(&placeholder).is_err());

    Arc::clone(&runner).submit(started).await;
    assert_eq!(state.lock().unwrap().uploaded, vec!["dok.pdf"]);
    assert!(
        store
            .lock()
            .unwrap()
            .get_job(&placeholder)
            .unwrap()
            .is_none()
    );

    let running = store
        .lock()
        .unwrap()
        .get_job("batches/fake-1")
        .unwrap()
        .unwrap();
    assert_eq!(running.status, JobStatus::Running);
    assert_eq!(running.file_paths, vec![pdf.display().to_string()]);

    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(succeeded_poll()));
    runner.poll_running_jobs().await;

    let done = store
        .lock()
        .unwrap()
        .get_job("batches/fake-1")
        .unwrap()
        .unwrap();
    assert_eq!(done.status, JobStatus::Succeeded);
    assert_eq!(done.rows.len(), 2);
    assert_eq!(done.rows[0].key, "prompt-1");
    assert_eq!(done.rows[1].key, "prompt-2");
    assert_eq!(done.api_model.as_deref(), Some("gemini-4-carbon-001"));

    let events = sink.events.lock().unwrap();
    assert!(events.iter().any(|e| matches!(
        e,
        JobEvent::Updated { name, previous_name: Some(prev), status: JobStatus::Running }
        if name == "batches/fake-1" && prev == &placeholder
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        JobEvent::Progress { step, .. } if step.contains("dok.pdf")
    )));
}

#[tokio::test]
async fn upload_failure_marks_placeholder_failed_with_step() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("fehler.pdf");
    std::fs::write(&pdf, b"pdf").unwrap();

    let TestHarness {
        runner,
        store,
        state,
        sink: _sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    state.lock().unwrap().upload_error = Some("HTTP 500: Upload abgelehnt".to_string());

    let started = runner
        .start(sample_request(vec![pdf.display().to_string()]))
        .await
        .unwrap();
    let placeholder = started.placeholder.clone();
    Arc::clone(&runner).submit(started).await;

    let failed = store
        .lock()
        .unwrap()
        .get_job(&placeholder)
        .unwrap()
        .unwrap();
    assert_eq!(failed.status, JobStatus::Failed);
    let msg = failed.error.unwrap()["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(msg.contains("Datei hochladen"));
    assert!(msg.contains("fehler.pdf"));
}

#[tokio::test]
async fn stops_auto_polling_after_three_transient_errors_and_resets_manually() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;

    for _ in 0..3 {
        state
            .lock()
            .unwrap()
            .poll_results
            .push_back(Err(CoreError::Http("Timeout".to_string())));
    }
    for _ in 0..4 {
        runner.poll_running_jobs().await;
    }
    // Nach 3 Fehlern wird der 4. automatische Durchlauf übersprungen.
    assert_eq!(state.lock().unwrap().poll_calls, 3);
    assert!(sink.events.lock().unwrap().iter().any(|e| matches!(
        e,
        JobEvent::PollError {
            errors: 3,
            gave_up: true,
            ..
        }
    )));

    // Manuelles „Erneut prüfen“ setzt zurück und holt das Ergebnis ab.
    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(succeeded_poll()));
    runner.reset_and_poll("batches/fake-1").await.unwrap();
    assert_eq!(state.lock().unwrap().poll_calls, 4);
    assert_eq!(
        store
            .lock()
            .unwrap()
            .get_job("batches/fake-1")
            .unwrap()
            .unwrap()
            .status,
        JobStatus::Succeeded
    );
}

#[tokio::test]
async fn fatal_404_stops_auto_polling_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store: _store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;

    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Err(CoreError::Provider {
            provider: "Gemini".to_string(),
            message: "HTTP 404: Batch nicht gefunden".to_string(),
        }));
    runner.poll_running_jobs().await;
    runner.poll_running_jobs().await;

    assert_eq!(state.lock().unwrap().poll_calls, 1);
    assert!(sink.events.lock().unwrap().iter().any(|e| matches!(
        e,
        JobEvent::PollError {
            errors: 3,
            gave_up: true,
            ..
        }
    )));
}

#[tokio::test]
async fn delete_during_poll_does_not_recreate_job_and_removes_artifacts() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;

    let artifacts = ArtifactStore::new(dir.path());
    let saved = artifacts
        .save_artifact("batches/fake-1", "prompt-1", "img1", "plot.png", b"png")
        .unwrap();
    let artifact_path = dir.path().join(saved.path.unwrap());
    assert!(artifact_path.exists());

    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    {
        let mut guard = state.lock().unwrap();
        guard.poll_gate = Some((Arc::clone(&entered), Arc::clone(&release)));
        guard.poll_results.push_back(Ok(succeeded_poll()));
    }

    let runner_clone = Arc::clone(&runner);
    let poll_task =
        tokio::spawn(async move { runner_clone.poll_job("batches/fake-1", false).await });
    entered.notified().await;

    assert!(runner.delete_job("batches/fake-1").unwrap());
    assert!(!artifact_path.exists());
    release.notify_one();
    poll_task.await.unwrap().unwrap();

    assert!(
        store
            .lock()
            .unwrap()
            .get_job("batches/fake-1")
            .unwrap()
            .is_none()
    );
    assert!(sink.events.lock().unwrap().iter().any(|e| matches!(
        e,
        JobEvent::Removed { name } if name == "batches/fake-1"
    )));
}

#[tokio::test]
async fn recovers_interrupted_submitting_and_resumes_running_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("restart.sqlite");

    // Vor „Neustart“: ein hängender Submitting-Eintrag und ein Running-Eintrag.
    {
        let mut store = JobStore::open(&db_path).unwrap();
        let submitting = JobEntry {
            name: "lokal/abgebrochen".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Batch,
            label: "Unterbrochen".to_string(),
            model: "gemini-4-carbon".to_string(),
            files: Vec::new(),
            file_paths: Vec::new(),
            prompts: BTreeMap::from([("prompt-1".to_string(), "Hi".to_string())]),
            system: String::new(),
            think: "Standard".to_string(),
            max_out: 32_768,
            cache: None,
            code: Some(false),
            interactions: None,
            description: None,
            created: "2026-12-20T10:00:00".to_string(),
            status: JobStatus::Submitting,
            provider_state: None,
            api_model: None,
            container_id: None,
            error: None,
            rows: Vec::new(),
        };
        let mut running = submitting.clone();
        running.name = "batches/nach-neustart".to_string();
        running.status = JobStatus::Running;
        store.upsert_job(&submitting).unwrap();
        store.upsert_job(&running).unwrap();
    }

    // Neuer Runner auf derselben Datei-DB.
    let TestHarness {
        runner,
        store,
        state,
        sink: _sink,
    } = setup(JobStore::open(&db_path).unwrap(), dir.path());
    assert_eq!(runner.recover_interrupted().unwrap(), 1);
    let recovered = store
        .lock()
        .unwrap()
        .get_job("lokal/abgebrochen")
        .unwrap()
        .unwrap();
    assert_eq!(recovered.status, JobStatus::Failed);

    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(succeeded_poll()));
    runner.poll_running_jobs().await;
    assert_eq!(
        store
            .lock()
            .unwrap()
            .get_job("batches/nach-neustart")
            .unwrap()
            .unwrap()
            .status,
        JobStatus::Succeeded
    );
}

#[tokio::test]
async fn rejects_openai_and_handles_cancel_reuse_and_continue() {
    let dir = tempfile::tempdir().unwrap();
    let keep = dir.path().join("bleibt.pdf");
    let gone = dir.path().join("weg.pdf");
    std::fs::write(&keep, b"ok").unwrap();

    let TestHarness {
        runner,
        store,
        state,
        sink: _sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let mut oai_req = sample_request(Vec::new());
    oai_req.provider = Provider::OpenAi;
    assert!(
        runner
            .start(oai_req)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("#4")
    );

    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    runner.cancel_job("batches/fake-1").await.unwrap();
    assert_eq!(state.lock().unwrap().cancelled, vec!["batches/fake-1"]);

    let mut entry = store
        .lock()
        .unwrap()
        .get_job("batches/fake-1")
        .unwrap()
        .unwrap();
    entry.files = vec!["bleibt.pdf".to_string(), "weg.pdf".to_string()];
    entry.file_paths = vec![keep.display().to_string(), gone.display().to_string()];
    entry.rows = vec![JobRow {
        key: "prompt-1".to_string(),
        prompt: "Hallo Welt".to_string(),
        text: "Erste Antwort".to_string(),
        thinking: None,
        model: "gemini-4-carbon".to_string(),
        finish: "STOP".to_string(),
        usage: TokenUsage::default(),
        error: None,
        secs: None,
        files: Vec::new(),
        replay_steps: Vec::new(),
    }];

    let reused = reuse_inputs(&entry, Path::exists);
    assert_eq!(reused.file_paths, vec![keep.display().to_string()]);
    assert_eq!(reused.missing_files, vec!["weg.pdf"]);
    assert!(reused.note.contains("weg.pdf"));
    assert_eq!(reused.prompts_text, "Hallo Welt\n---\nZweite Frage");

    let continued = continue_conversation(&entry, "prompt-1", Path::exists).unwrap();
    assert!(
        continued
            .prompts_text
            .contains("[Bisheriger Gesprächsverlauf]")
    );
    assert!(continued.prompts_text.contains("Erste Antwort"));
    assert!(continued.prompts_text.contains("[Mein neuer Prompt]"));
    assert!(continued.note.contains("1 Runde(n)"));
}

#[tokio::test]
async fn auto_names_empty_label_on_start() {
    let dir = tempfile::tempdir().unwrap();
    let namer_state = Arc::new(Mutex::new(FakeNamerState {
        result: Some(Ok("Kapitel 3 einfach erklärt".to_string())),
        calls: Vec::new(),
    }));
    let namer = Arc::new(FakeNamer {
        state: Arc::clone(&namer_state),
    });
    let TestHarness {
        runner,
        store,
        state,
        sink,
    } = setup_with_namer(
        JobStore::open_in_memory().unwrap(),
        dir.path(),
        Some(namer),
        None,
    );

    let mut req = sample_request(Vec::new());
    req.label = "   ".to_string();
    req.auto_name = true;
    req.name_model = "gemini-3.8-flash".to_string();
    req.name_think = "low".to_string();
    let started = runner.start(req).await.unwrap();
    let placeholder = started.placeholder.clone();
    Arc::clone(&runner).submit(started).await;

    let saved = store
        .lock()
        .unwrap()
        .get_job("batches/fake-1")
        .unwrap()
        .unwrap();
    assert_eq!(saved.label, "Kapitel 3 einfach erklärt");
    assert_eq!(
        state.lock().unwrap().started_labels,
        vec!["Kapitel 3 einfach erklärt"]
    );
    let calls = namer_state.lock().unwrap().calls.clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1.model, "gemini-3.8-flash");
    assert_eq!(calls[0].1.thinking_level, "low");

    let events = sink.events.lock().unwrap().clone();
    assert!(events.iter().any(|e| matches!(
        e,
        JobEvent::Progress { name, step } if name == &placeholder && step.contains("Erzeuge den Namen")
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        JobEvent::LabelChosen {
            name,
            previous_name,
            label,
            generated: true,
            warning: None,
        } if name == "batches/fake-1"
            && previous_name.as_deref() == Some(placeholder.as_str())
            && label == "Kapitel 3 einfach erklärt"
    )));
}

#[tokio::test]
async fn skips_auto_naming_when_typed_or_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let namer_state = Arc::new(Mutex::new(FakeNamerState::default()));
    let namer = Arc::new(FakeNamer {
        state: Arc::clone(&namer_state),
    });
    let TestHarness {
        runner,
        store,
        state: _state,
        sink,
    } = setup_with_namer(
        JobStore::open_in_memory().unwrap(),
        dir.path(),
        Some(namer),
        None,
    );

    let mut typed = sample_request(Vec::new());
    typed.label = "  Eigener Name  ".to_string();
    typed.auto_name = true;
    let started_typed = runner.start(typed).await.unwrap();
    Arc::clone(&runner).submit(started_typed).await;
    assert_eq!(
        store
            .lock()
            .unwrap()
            .get_job("batches/fake-1")
            .unwrap()
            .unwrap()
            .label,
        "Eigener Name"
    );

    let mut disabled = sample_request(Vec::new());
    disabled.label = String::new();
    disabled.auto_name = false;
    let started_disabled = runner.start(disabled).await.unwrap();
    Arc::clone(&runner).submit(started_disabled).await;
    assert!(
        store
            .lock()
            .unwrap()
            .get_job("batches/fake-1")
            .unwrap()
            .unwrap()
            .label
            .starts_with("gemini-")
    );
    assert!(namer_state.lock().unwrap().calls.is_empty());
    assert!(
        !sink
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, JobEvent::LabelChosen { .. }))
    );
}

async fn run_auto_named_and_find_warning(
    namer: Option<Arc<dyn JobNamer>>,
    namer_error: Option<String>,
) -> (JobEntry, Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store,
        state: _state,
        sink,
    } = setup_with_namer(
        JobStore::open_in_memory().unwrap(),
        dir.path(),
        namer,
        namer_error,
    );
    let mut req = sample_request(Vec::new());
    req.label = String::new();
    req.auto_name = true;
    let started = runner.start(req).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    let saved = store
        .lock()
        .unwrap()
        .get_job("batches/fake-1")
        .unwrap()
        .unwrap();
    let warning = sink.events.lock().unwrap().iter().find_map(|e| match e {
        JobEvent::LabelChosen {
            generated: false,
            warning: Some(w),
            ..
        } => Some(w.clone()),
        _ => None,
    });
    (saved, warning)
}

#[tokio::test]
async fn auto_naming_failures_and_missing_key_never_block_job_start() {
    let (no_key_job, no_key_warning) = run_auto_named_and_find_warning(None, None).await;
    assert_eq!(no_key_job.status, JobStatus::Running);
    assert!(no_key_job.label.starts_with("gemini-"));
    assert!(no_key_warning.is_none());

    let err_namer = Arc::new(FakeNamer {
        state: Arc::new(Mutex::new(FakeNamerState {
            result: Some(Err(CoreError::Http(
                "429 Fehler mit AQ.AbCdEfGhIjKlMnOpQrStUvWxYz0123456".to_string(),
            ))),
            calls: Vec::new(),
        })),
    });
    let (err_job, err_warning) = run_auto_named_and_find_warning(Some(err_namer), None).await;
    assert_eq!(err_job.status, JobStatus::Running);
    assert!(err_job.label.starts_with("gemini-"));
    let warning = err_warning.expect("Warnung erwartet");
    assert!(warning.contains("429"));
    assert!(!warning.contains("AbCdEfGhIjKlMnOpQrStUvWxYz"));

    let empty_namer = Arc::new(FakeNamer {
        state: Arc::new(Mutex::new(FakeNamerState {
            result: Some(Ok("   ".to_string())),
            calls: Vec::new(),
        })),
    });
    let (empty_job, empty_warning) = run_auto_named_and_find_warning(Some(empty_namer), None).await;
    assert_eq!(empty_job.status, JobStatus::Running);
    assert!(empty_warning.unwrap().contains("keinen Namen"));

    let (factory_job, factory_warning) =
        run_auto_named_and_find_warning(None, Some("Keyring nicht erreichbar".to_string())).await;
    assert_eq!(factory_job.status, JobStatus::Running);
    assert!(
        factory_warning
            .unwrap()
            .contains("Keyring nicht erreichbar")
    );
}

#[tokio::test]
async fn updates_job_details_and_rejects_submitting_or_missing() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store: _store,
        state: _state,
        sink,
    } = setup_with_namer(JobStore::open_in_memory().unwrap(), dir.path(), None, None);

    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    let placeholder = started.placeholder.clone();
    assert!(
        runner
            .update_job_details(&placeholder, "Neu", "Notiz")
            .unwrap_err()
            .to_string()
            .contains("läuft noch")
    );
    Arc::clone(&runner).submit(started).await;
    assert!(
        runner
            .update_job_details("batches/fehlt", "X", "Y")
            .is_err()
    );

    let updated = runner
        .update_job_details(
            "batches/fake-1",
            "  Kapitel 3   für  Frau Müller ",
            " Zweite Fassung\n",
        )
        .unwrap();
    assert_eq!(updated.label, "Kapitel 3 für Frau Müller");
    assert_eq!(updated.description.as_deref(), Some("Zweite Fassung"));

    let cleared = runner
        .update_job_details("batches/fake-1", "   ", "  ")
        .unwrap();
    assert_eq!(cleared.label, "Kapitel 3 für Frau Müller");
    assert!(cleared.description.is_none());

    assert!(sink.events.lock().unwrap().iter().any(|e| matches!(
        e,
        JobEvent::Updated { name, previous_name: None, .. } if name == "batches/fake-1"
    )));
}

#[tokio::test]
async fn generates_label_in_prompt_order_and_preserves_description() {
    let dir = tempfile::tempdir().unwrap();
    let namer_state = Arc::new(Mutex::new(FakeNamerState {
        result: Some(Ok("Fristen auflisten".to_string())),
        calls: Vec::new(),
    }));
    let namer = Arc::new(FakeNamer {
        state: Arc::clone(&namer_state),
    });
    let TestHarness {
        runner,
        store,
        state: _state,
        sink: _sink,
    } = setup_with_namer(
        JobStore::open_in_memory().unwrap(),
        dir.path(),
        Some(namer),
        None,
    );

    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    {
        let mut guard = store.lock().unwrap();
        let mut entry = guard.get_job("batches/fake-1").unwrap().unwrap();
        entry.prompts = BTreeMap::from([
            ("prompt-10".to_string(), "Zehnte Frage".to_string()),
            ("prompt-2".to_string(), "Zweite Frage".to_string()),
            ("prompt-1".to_string(), "Erste Frage".to_string()),
        ]);
        guard.upsert_job(&entry).unwrap();
    }
    runner
        .update_job_details("batches/fake-1", "", "Bleibt stehen")
        .unwrap();

    let generated = runner
        .generate_job_label("batches/fake-1", "gemini-3.5-flash-lite", "high")
        .await
        .unwrap();
    assert_eq!(generated.label, "Fristen auflisten");
    assert_eq!(generated.description.as_deref(), Some("Bleibt stehen"));
    let first_call = namer_state.lock().unwrap().calls[0].clone();
    assert_eq!(
        first_call.0,
        vec!["Erste Frage", "Zweite Frage", "Zehnte Frage"]
    );
    assert_eq!(first_call.1.thinking_level, "high");

    namer_state.lock().unwrap().result = Some(Err(CoreError::Http("429 Quota".to_string())));
    let err = runner
        .generate_job_label("batches/fake-1", "", "")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("429 Quota"));
    assert_eq!(
        store
            .lock()
            .unwrap()
            .get_job("batches/fake-1")
            .unwrap()
            .unwrap()
            .label,
        "Fristen auflisten"
    );

    namer_state.lock().unwrap().result = Some(Ok("   ".to_string()));
    let empty_err = runner
        .generate_job_label("batches/fake-1", "", "")
        .await
        .unwrap_err();
    assert!(empty_err.to_string().contains("keinen Namen"));
    assert_eq!(
        store
            .lock()
            .unwrap()
            .get_job("batches/fake-1")
            .unwrap()
            .unwrap()
            .label,
        "Fristen auflisten"
    );

    let no_key = setup_with_namer(JobStore::open_in_memory().unwrap(), dir.path(), None, None);
    let started = no_key
        .runner
        .start(sample_request(Vec::new()))
        .await
        .unwrap();
    Arc::clone(&no_key.runner).submit(started).await;
    let missing_err = no_key
        .runner
        .generate_job_label("batches/fake-1", "", "")
        .await
        .unwrap_err();
    assert!(missing_err.to_string().contains("Gemini API-Key"));
}

#[tokio::test]
async fn cross_provider_naming_uses_gemini_namer_without_blocking_without_key() {
    struct OpenAiFakeProvider;

    #[async_trait]
    impl BatchProvider for OpenAiFakeProvider {
        fn provider(&self) -> Provider {
            Provider::OpenAi
        }
        async fn upload_file(&self, f: &str, _: &[u8], m: &str) -> Result<UploadedFile, CoreError> {
            Ok(UploadedFile {
                id: format!("file-{f}"),
                original_name: f.to_string(),
                mime_type: m.to_string(),
                sha256: "abc".to_string(),
            })
        }
        async fn start_batch(&self, req: BatchStartRequest) -> Result<BatchJobHandle, CoreError> {
            Ok(BatchJobHandle::batch(
                format!("batch_{}", req.label),
                req.prompts
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (format!("prompt-{}", i + 1), p.clone()))
                    .collect(),
            ))
        }
        async fn poll_batch(&self, _: &BatchJobHandle) -> Result<BatchPollResult, CoreError> {
            Ok(BatchPollResult {
                status: JobStatus::Running,
                provider_state: "in_progress".to_string(),
                rows: None,
                error: None,
                api_model: None,
            })
        }
        async fn cancel_batch(&self, _: &BatchJobHandle) -> Result<(), CoreError> {
            Ok(())
        }
    }

    struct CrossFactory(Option<Arc<dyn JobNamer>>);
    impl ProviderFactory for CrossFactory {
        fn create(&self, _: Provider) -> Result<Arc<dyn BatchProvider>, CoreError> {
            Ok(Arc::new(OpenAiFakeProvider))
        }
        fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
            Ok(self.0.clone())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let namer_state = Arc::new(Mutex::new(FakeNamerState {
        result: Some(Ok("Vertrag prüfen".to_string())),
        calls: Vec::new(),
    }));
    let namer: Arc<dyn JobNamer> = Arc::new(FakeNamer {
        state: Arc::clone(&namer_state),
    });
    let runner = Arc::new(JobRunner::new(
        Arc::clone(&store),
        Arc::new(CrossFactory(Some(namer))),
        Arc::new(CollectingSink::default()),
        ArtifactStore::new(dir.path()),
    ));
    let mut entry = JobEntry {
        name: "batch_alt".to_string(),
        provider: Provider::OpenAi,
        mode: ExecutionMode::Batch,
        label: "openai-20261221-0500".to_string(),
        model: "gpt-6.3-astra".to_string(),
        files: Vec::new(),
        file_paths: Vec::new(),
        prompts: BTreeMap::from([("prompt-1".to_string(), "Prüfe den Vertrag".to_string())]),
        system: String::new(),
        think: "Standard".to_string(),
        max_out: 32_768,
        cache: None,
        code: None,
        interactions: None,
        description: None,
        created: "2026-12-21T05:00:00".to_string(),
        status: JobStatus::Succeeded,
        provider_state: None,
        api_model: None,
        container_id: None,
        error: None,
        rows: Vec::new(),
    };
    store.lock().unwrap().upsert_job(&entry).unwrap();

    // Auch für OpenAI-Jobs nutzt generate_job_label den Gemini-Namer.
    entry = runner
        .generate_job_label("batch_alt", "gemini-3.5-flash-lite", "medium")
        .await
        .unwrap();
    assert_eq!(entry.label, "Vertrag prüfen");
    assert_eq!(namer_state.lock().unwrap().calls.len(), 1);
}

fn count_events(sink: &CollectingSink, pred: impl Fn(&JobEvent) -> bool) -> usize {
    sink.events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| pred(e))
        .count()
}

#[tokio::test]
async fn unchanged_poll_emits_polled_but_no_update() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store: _store,
        state: _state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    // Erste Abfrage setzt erstmals den Anbieter-Status (Änderung); danach ist alles stabil.
    runner.poll_running_jobs().await;
    let updates_before = count_events(&sink, |e| matches!(e, JobEvent::Updated { .. }));

    runner.poll_running_jobs().await;
    runner.poll_running_jobs().await;

    assert_eq!(
        count_events(&sink, |e| matches!(e, JobEvent::Polled { .. })),
        3
    );
    assert_eq!(
        count_events(&sink, |e| matches!(e, JobEvent::Updated { .. })),
        updates_before
    );
}

#[tokio::test]
async fn state_change_poll_emits_polled_and_update() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store: _store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    let updates_before = count_events(&sink, |e| matches!(e, JobEvent::Updated { .. }));

    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(succeeded_poll()));
    runner.poll_running_jobs().await;

    assert!(sink.events.lock().unwrap().iter().any(|e| matches!(
        e,
        JobEvent::Polled {
            status: JobStatus::Succeeded,
            ..
        }
    )));
    assert_eq!(
        count_events(&sink, |e| matches!(e, JobEvent::Updated { .. })),
        updates_before + 1
    );
}

#[tokio::test]
async fn successful_poll_after_error_emits_polled() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store: _store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());
    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;

    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Err(CoreError::Http("Timeout".to_string())));
    runner.poll_running_jobs().await;
    assert_eq!(
        count_events(&sink, |e| matches!(e, JobEvent::Polled { .. })),
        0
    );

    runner.poll_running_jobs().await;
    assert_eq!(
        count_events(&sink, |e| matches!(e, JobEvent::Polled { .. })),
        1
    );
}

fn finished_events(sink: &CollectingSink) -> Vec<JobEvent> {
    sink.events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, JobEvent::Finished { .. }))
        .cloned()
        .collect()
}

#[tokio::test]
async fn running_to_terminal_transitions_emit_exactly_one_finished_event() {
    let cases = [
        (
            ExecutionMode::Batch,
            JobStatus::Succeeded,
            "JOB_STATE_SUCCEEDED",
        ),
        (
            ExecutionMode::Background,
            JobStatus::Failed,
            "JOB_STATE_FAILED",
        ),
        (
            ExecutionMode::Batch,
            JobStatus::Cancelled,
            "JOB_STATE_CANCELLED",
        ),
        (
            ExecutionMode::Batch,
            JobStatus::Expired,
            "JOB_STATE_EXPIRED",
        ),
    ];

    for (mode, expected_status, provider_state) in cases {
        let dir = tempfile::tempdir().unwrap();
        let TestHarness {
            runner,
            store: _store,
            state,
            sink,
        } = setup(JobStore::open_in_memory().unwrap(), dir.path());

        let mut req = sample_request(Vec::new());
        req.mode = mode;
        req.label = format!("Lauf-{provider_state}");
        let started = runner.start(req).await.unwrap();
        Arc::clone(&runner).submit(started).await;

        state
            .lock()
            .unwrap()
            .poll_results
            .push_back(Ok(BatchPollResult {
                status: expected_status,
                provider_state: provider_state.to_string(),
                rows: None,
                error: None,
                api_model: None,
            }));
        runner.poll_running_jobs().await;
        // Wiederholter Poll nach Abschluss darf kein zweites Finished senden.
        runner.poll_running_jobs().await;
        runner.poll_job("batches/fake-1", true).await.unwrap();

        let emitted = finished_events(&sink);
        assert_eq!(emitted.len(), 1, "genau ein Finished für {provider_state}");
        assert_eq!(
            emitted[0],
            JobEvent::Finished {
                name: "batches/fake-1".to_string(),
                label: format!("Lauf-{provider_state}"),
                provider: Provider::Gemini,
                mode,
                status: expected_status,
            }
        );
    }
}

#[tokio::test]
async fn non_terminal_polls_submit_failures_and_detail_edits_emit_no_finished_event() {
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("kaputt.pdf");
    std::fs::write(&pdf, b"pdf").unwrap();

    let TestHarness {
        runner,
        store: _store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());

    // 1. submitting -> failed (Upload-Fehler) sendet kein Finished
    state.lock().unwrap().upload_error = Some("Upload fehlgeschlagen".to_string());
    let failed_start = runner
        .start(sample_request(vec![pdf.display().to_string()]))
        .await
        .unwrap();
    Arc::clone(&runner).submit(failed_start).await;
    assert!(finished_events(&sink).is_empty());

    // 2. running -> running (inkl. PENDING -> RUNNING) sendet kein Finished
    state.lock().unwrap().upload_error = None;
    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    for provider_state in [
        "JOB_STATE_PENDING",
        "JOB_STATE_RUNNING",
        "JOB_STATE_RUNNING",
    ] {
        state
            .lock()
            .unwrap()
            .poll_results
            .push_back(Ok(BatchPollResult {
                status: JobStatus::Running,
                provider_state: provider_state.to_string(),
                rows: None,
                error: None,
                api_model: None,
            }));
        runner.poll_running_jobs().await;
    }
    assert!(finished_events(&sink).is_empty());

    // 3. Bearbeiten eines bereits beendeten Jobs sendet kein Finished
    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(succeeded_poll()));
    runner.poll_running_jobs().await;
    assert_eq!(finished_events(&sink).len(), 1);

    runner
        .update_job_details("batches/fake-1", "Neuer Titel", "Notiz")
        .unwrap();
    assert_eq!(finished_events(&sink).len(), 1);
}

#[tokio::test]
async fn cancel_job_transition_emits_single_cancelled_finished_event() {
    let dir = tempfile::tempdir().unwrap();
    let TestHarness {
        runner,
        store: _store,
        state,
        sink,
    } = setup(JobStore::open_in_memory().unwrap(), dir.path());

    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    state
        .lock()
        .unwrap()
        .poll_results
        .push_back(Ok(BatchPollResult {
            status: JobStatus::Cancelled,
            provider_state: "JOB_STATE_CANCELLED".to_string(),
            rows: None,
            error: None,
            api_model: None,
        }));

    runner.cancel_job("batches/fake-1").await.unwrap();
    assert_eq!(
        finished_events(&sink),
        vec![JobEvent::Finished {
            name: "batches/fake-1".to_string(),
            label: "Integrationslauf".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Batch,
            status: JobStatus::Cancelled,
        }]
    );
}

#[derive(Default)]
struct SecretAwareLog {
    create_calls: HashMap<Provider, usize>,
    polled_keys: Vec<(Provider, String, String)>,
}

struct KeySnapshotProvider {
    provider: Provider,
    api_key: String,
    log: Arc<Mutex<SecretAwareLog>>,
}

#[async_trait]
impl BatchProvider for KeySnapshotProvider {
    fn provider(&self) -> Provider {
        self.provider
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
            sha256: "abc".to_string(),
        })
    }

    async fn start_batch(&self, request: BatchStartRequest) -> Result<BatchJobHandle, CoreError> {
        let prompts = request
            .prompts
            .iter()
            .enumerate()
            .map(|(i, p)| (format!("prompt-{}", i + 1), p.clone()))
            .collect();
        Ok(BatchJobHandle::batch("batches/cache-start", prompts))
    }

    async fn poll_batch(&self, handle: &BatchJobHandle) -> Result<BatchPollResult, CoreError> {
        self.log.lock().unwrap().polled_keys.push((
            self.provider,
            handle.job_name.clone(),
            self.api_key.clone(),
        ));
        Ok(BatchPollResult {
            status: JobStatus::Running,
            provider_state: "JOB_STATE_RUNNING".to_string(),
            rows: None,
            error: None,
            api_model: None,
        })
    }

    async fn cancel_batch(&self, _handle: &BatchJobHandle) -> Result<(), CoreError> {
        Ok(())
    }
}

struct SecretAwareFactory {
    secrets: Arc<InMemorySecretStore>,
    log: Arc<Mutex<SecretAwareLog>>,
    block_once: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
}

impl SecretAwareFactory {
    fn new(secrets: Arc<InMemorySecretStore>, log: Arc<Mutex<SecretAwareLog>>) -> Self {
        Self {
            secrets,
            log,
            block_once: Mutex::new(None),
        }
    }

    fn create_calls(&self, provider: Provider) -> usize {
        self.log
            .lock()
            .unwrap()
            .create_calls
            .get(&provider)
            .copied()
            .unwrap_or(0)
    }
}

impl ProviderFactory for SecretAwareFactory {
    fn create(&self, provider: Provider) -> Result<Arc<dyn BatchProvider>, CoreError> {
        *self
            .log
            .lock()
            .unwrap()
            .create_calls
            .entry(provider)
            .or_insert(0) += 1;
        let Some((key, _)) = self.secrets.get_api_key(provider)? else {
            return Err(CoreError::Validation(format!(
                "Kein API-Key für {} vorhanden.",
                provider.display_name()
            )));
        };
        if let Some((entered, release)) = self.block_once.lock().unwrap().take() {
            let _ = entered.send(());
            let _ = release.recv();
        }
        Ok(Arc::new(KeySnapshotProvider {
            provider,
            api_key: key,
            log: Arc::clone(&self.log),
        }))
    }
}

fn running_job(name: &str, provider: Provider) -> JobEntry {
    JobEntry {
        name: name.to_string(),
        provider,
        mode: ExecutionMode::Batch,
        label: format!("Job {name}"),
        model: "gemini-4-carbon".to_string(),
        files: Vec::new(),
        file_paths: Vec::new(),
        prompts: BTreeMap::from([("prompt-1".to_string(), "Hi".to_string())]),
        system: String::new(),
        think: "Standard".to_string(),
        max_out: 32_768,
        cache: None,
        code: Some(false),
        interactions: None,
        description: None,
        created: "2026-12-28T23:00:00".to_string(),
        status: JobStatus::Running,
        provider_state: None,
        api_model: None,
        container_id: None,
        error: None,
        rows: Vec::new(),
    }
}

#[tokio::test]
async fn reuses_cached_provider_clients_across_poll_cycles_and_actions() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let secrets = Arc::new(InMemorySecretStore::default());
    secrets.set_api_key(Provider::Gemini, "gem-key").unwrap();
    secrets.set_api_key(Provider::OpenAi, "oai-key").unwrap();
    let log = Arc::new(Mutex::new(SecretAwareLog::default()));
    let factory = Arc::new(SecretAwareFactory::new(
        Arc::clone(&secrets),
        Arc::clone(&log),
    ));
    let runner = Arc::new(JobRunner::new(
        Arc::clone(&store),
        Arc::clone(&factory) as Arc<dyn ProviderFactory>,
        Arc::new(CollectingSink::default()),
        ArtifactStore::new(dir.path()),
    ));

    {
        let mut guard = store.lock().unwrap();
        guard
            .upsert_job(&running_job("batches/gem-1", Provider::Gemini))
            .unwrap();
        guard
            .upsert_job(&running_job("batches/gem-2", Provider::Gemini))
            .unwrap();
        guard
            .upsert_job(&running_job("batch_oai-1", Provider::OpenAi))
            .unwrap();
    }

    runner.poll_running_jobs().await;
    runner.poll_running_jobs().await;
    runner.poll_job("batches/gem-1", false).await.unwrap();
    runner.poll_job("batch_oai-1", true).await.unwrap();
    assert_eq!(factory.create_calls(Provider::Gemini), 1);
    assert_eq!(factory.create_calls(Provider::OpenAi), 1);

    let started = runner.start(sample_request(Vec::new())).await.unwrap();
    Arc::clone(&runner).submit(started).await;
    runner.poll_running_jobs().await;
    runner.cancel_job("batches/cache-start").await.unwrap();
    assert_eq!(factory.create_calls(Provider::Gemini), 1);
}

#[tokio::test]
async fn rebuilds_cached_provider_after_key_change_and_deletion() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let secrets = Arc::new(InMemorySecretStore::default());
    secrets.set_api_key(Provider::Gemini, "key-v1").unwrap();
    let log = Arc::new(Mutex::new(SecretAwareLog::default()));
    let factory = Arc::new(SecretAwareFactory::new(
        Arc::clone(&secrets),
        Arc::clone(&log),
    ));
    let sink = Arc::new(CollectingSink::default());
    let runner = Arc::new(JobRunner::new(
        Arc::clone(&store),
        Arc::clone(&factory) as Arc<dyn ProviderFactory>,
        Arc::clone(&sink) as Arc<dyn JobEventSink>,
        ArtifactStore::new(dir.path()),
    ));
    store
        .lock()
        .unwrap()
        .upsert_job(&running_job("batches/gem-1", Provider::Gemini))
        .unwrap();

    runner.poll_running_jobs().await;
    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 1);

    // Invalidierung eines anderen Anbieters lässt den Gemini-Cache unangetastet.
    runner.invalidate_provider(Provider::OpenAi);
    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 1);

    // Key-Wechsel + Invalidierung baut genau einmal mit dem neuen Schlüssel neu.
    secrets.set_api_key(Provider::Gemini, "key-v2").unwrap();
    runner.invalidate_provider(Provider::Gemini);
    runner.poll_running_jobs().await;
    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 2);

    let polled_keys: Vec<String> = log
        .lock()
        .unwrap()
        .polled_keys
        .iter()
        .map(|(_, _, key)| key.clone())
        .collect();
    assert_eq!(
        polled_keys,
        vec!["key-v1", "key-v1", "key-v1", "key-v2", "key-v2"]
    );

    // Key-Löschung + Invalidierung verwirft den Client und pollt nicht mehr mit key-v2.
    secrets.delete_api_key(Provider::Gemini).unwrap();
    runner.invalidate_provider(Provider::Gemini);
    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 3);
    assert_eq!(log.lock().unwrap().polled_keys.len(), 5);
    assert!(sink.events.lock().unwrap().iter().any(|e| matches!(
        e,
        JobEvent::PollError { name, message, .. }
            if name == "batches/gem-1" && message.contains("Kein API-Key")
    )));
}

#[tokio::test]
async fn deduplicates_factory_errors_per_cycle_without_caching_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let secrets = Arc::new(InMemorySecretStore::default());
    let log = Arc::new(Mutex::new(SecretAwareLog::default()));
    let factory = Arc::new(SecretAwareFactory::new(
        Arc::clone(&secrets),
        Arc::clone(&log),
    ));
    let sink = Arc::new(CollectingSink::default());
    let runner = Arc::new(JobRunner::new(
        Arc::clone(&store),
        Arc::clone(&factory) as Arc<dyn ProviderFactory>,
        Arc::clone(&sink) as Arc<dyn JobEventSink>,
        ArtifactStore::new(dir.path()),
    ));
    {
        let mut guard = store.lock().unwrap();
        guard
            .upsert_job(&running_job("batches/gem-1", Provider::Gemini))
            .unwrap();
        guard
            .upsert_job(&running_job("batches/gem-2", Provider::Gemini))
            .unwrap();
    }

    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 1);
    assert_eq!(
        count_events(&sink, |e| matches!(e, JobEvent::PollError { .. })),
        2
    );

    // Ohne explizite Invalidierung wird nach einem Fehler im nächsten Zyklus neu versucht.
    secrets.set_api_key(Provider::Gemini, "key-late").unwrap();
    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 2);
    assert_eq!(log.lock().unwrap().polled_keys.len(), 2);

    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 2);
    assert_eq!(log.lock().unwrap().polled_keys.len(), 4);
}

#[tokio::test]
async fn does_not_cache_stale_client_when_invalidated_during_create() {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let secrets = Arc::new(InMemorySecretStore::default());
    secrets.set_api_key(Provider::Gemini, "key-v1").unwrap();
    let log = Arc::new(Mutex::new(SecretAwareLog::default()));
    let factory = Arc::new(SecretAwareFactory::new(
        Arc::clone(&secrets),
        Arc::clone(&log),
    ));
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    *factory.block_once.lock().unwrap() = Some((entered_tx, release_rx));

    let runner = Arc::new(JobRunner::new(
        Arc::clone(&store),
        Arc::clone(&factory) as Arc<dyn ProviderFactory>,
        Arc::new(CollectingSink::default()),
        ArtifactStore::new(dir.path()),
    ));
    store
        .lock()
        .unwrap()
        .upsert_job(&running_job("batches/gem-1", Provider::Gemini))
        .unwrap();

    let runner_clone = Arc::clone(&runner);
    let first_poll = tokio::spawn(async move { runner_clone.poll_running_jobs().await });

    // Auf dem separaten OS-Thread-Channel warten, bis factory.create("key-v1") läuft.
    tokio::task::spawn_blocking(move || entered_rx.recv().unwrap())
        .await
        .unwrap();
    secrets.set_api_key(Provider::Gemini, "key-v2").unwrap();
    runner.invalidate_provider(Provider::Gemini);
    release_tx.send(()).unwrap();
    first_poll.await.unwrap();

    runner.poll_running_jobs().await;
    assert_eq!(factory.create_calls(Provider::Gemini), 2);
    let polled_keys: Vec<String> = log
        .lock()
        .unwrap()
        .polled_keys
        .iter()
        .map(|(_, _, key)| key.clone())
        .collect();
    assert_eq!(polled_keys, vec!["key-v1", "key-v2"]);
}
