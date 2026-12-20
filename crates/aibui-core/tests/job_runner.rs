//! Offline-Integrationstests für `JobRunner`, `ProviderFactory`, Events und Übernahme.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex};

use aibui_core::{
    ArtifactStore, BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest, CoreError,
    ExecutionMode, JobEntry, JobEvent, JobEventSink, JobRow, JobRunner, JobStatus, JobStore,
    Provider, ProviderFactory, StartJobRequest, TokenUsage, UploadedFile, continue_conversation,
    reuse_inputs,
};
use async_trait::async_trait;
use tokio::sync::Notify;

#[derive(Default)]
struct FakeState {
    upload_error: Option<String>,
    start_error: Option<String>,
    poll_results: VecDeque<Result<BatchPollResult, CoreError>>,
    uploaded: Vec<String>,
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
        let guard = self.state.lock().unwrap();
        if let Some(err) = guard.start_error.clone() {
            return Err(CoreError::Provider {
                provider: "Gemini".to_string(),
                message: err,
            });
        }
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

struct FakeFactory {
    provider: Arc<FakeBatchProvider>,
    fail_with: Mutex<Option<String>>,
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
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(5),
                files: Vec::new(),
            },
            JobRow {
                key: "prompt-1".to_string(),
                prompt: "Hallo Welt".to_string(),
                text: "Antwort 1".to_string(),
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(3),
                files: Vec::new(),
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
        model: "gemini-4-carbon".to_string(),
        finish: "STOP".to_string(),
        usage: TokenUsage::default(),
        error: None,
        secs: None,
        files: Vec::new(),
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
