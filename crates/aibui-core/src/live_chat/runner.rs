//! Persistenter Live-Chat-Runner mit Tokio-Channels, sofortigem Stream-Abbruch und SQLite-Speicherung.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::CoreError;
use crate::jobs::events::{JobEvent, JobEventSink};
use crate::jobs::start::prepare_files;
use crate::live_chat::LiveChatProviderFactory;
use crate::live_chat::seed::LiveChatSeedTurn;
use crate::logging::mask_secrets;
use crate::naming::{default_label, normalize_label_input};
use crate::provider::{
    ExecutionMode, LiveChatMessage, LiveChatProvider, LiveChatRequest, LiveChatRole,
    LiveChatStreamEvent, Provider, UploadedFile, classify_file, provider_spec,
};
use crate::records::{JobEntry, JobRow, JobStatus, TokenUsage, prompt_key, prompt_key_number};
use crate::storage::JobStore;

const INTERRUPTED_CHAT_MESSAGE: &str =
    "Der Live-Chat-Stream wurde durch das Beenden der App unterbrochen.";

/// Live-Streaming-Ereignis für die Desktop-Oberfläche (Tauri-Event `live-chat-event`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveChatEvent {
    Progress {
        session_id: String,
        step: String,
    },
    ThinkingDelta {
        session_id: String,
        row_key: String,
        text: String,
    },
    TextDelta {
        session_id: String,
        row_key: String,
        text: String,
    },
    Completed {
        session_id: String,
        row_key: String,
        row: Box<JobRow>,
    },
    Cancelled {
        session_id: String,
        row_key: String,
        row: Box<JobRow>,
    },
    Failed {
        session_id: String,
        row_key: String,
        row: Box<JobRow>,
        message: String,
    },
}

/// Senke für [`LiveChatEvent`]-Meldungen (in Tauri: `AppHandle::emit`, in Tests: Sammler).
pub trait LiveChatEventSink: Send + Sync {
    fn emit(&self, event: LiveChatEvent);
}

/// Leere Senke für Tests ohne Listener.
#[derive(Debug, Default)]
pub struct NoopLiveChatEventSink;

impl LiveChatEventSink for NoopLiveChatEventSink {
    fn emit(&self, _event: LiveChatEvent) {}
}

/// Vom Frontend übergebene Daten zum Senden einer Live-Chat-Nachricht.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendLiveChatRequest {
    pub session_id: Option<String>,
    pub provider: Provider,
    pub model: String,
    pub label: String,
    pub system: String,
    pub file_paths: Vec<String>,
    pub think: String,
    pub max_out: u32,
    #[serde(default)]
    pub seed_turns: Vec<LiveChatSeedTurn>,
    pub prompt: String,
}

/// Antwort von `start_turn` mit stabiler Sitzungs- und Runden-ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedLiveChatTurn {
    pub session_id: String,
    pub row_key: String,
}

/// Internes Handle für die asynchrone Ausführung von [`LiveChatRunner::stream_turn`].
pub struct LiveChatTurnTask {
    pub session_id: String,
    pub row_key: String,
    provider: Arc<dyn LiveChatProvider>,
    file_paths: Vec<String>,
    file_names: Vec<String>,
    request: LiveChatRequest,
    prompt: String,
    cancel_rx: watch::Receiver<bool>,
}

struct ActiveStreamGuard {
    active: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
    session_id: String,
}

impl Drop for ActiveStreamGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.active.lock() {
            map.remove(&self.session_id);
        }
    }
}

struct StreamAccumulator {
    thinking: String,
    text: String,
    completed_row: Option<JobRow>,
    failed_message: Option<String>,
    started: Instant,
}

impl StreamAccumulator {
    fn new() -> Self {
        Self {
            thinking: String::new(),
            text: String::new(),
            completed_row: None,
            failed_message: None,
            started: Instant::now(),
        }
    }

    fn apply(
        &mut self,
        event: LiveChatStreamEvent,
        sink: &dyn LiveChatEventSink,
        session_id: &str,
        row_key: &str,
    ) {
        match event {
            LiveChatStreamEvent::ThinkingDelta { text } => {
                self.thinking.push_str(&text);
                sink.emit(LiveChatEvent::ThinkingDelta {
                    session_id: session_id.to_string(),
                    row_key: row_key.to_string(),
                    text,
                });
            }
            LiveChatStreamEvent::TextDelta { text } => {
                self.text.push_str(&text);
                sink.emit(LiveChatEvent::TextDelta {
                    session_id: session_id.to_string(),
                    row_key: row_key.to_string(),
                    text,
                });
            }
            LiveChatStreamEvent::Completed { row } => self.completed_row = Some(*row),
            LiveChatStreamEvent::Failed { message } => self.failed_message = Some(message),
        }
    }

    fn drain(
        &mut self,
        rx: &mut mpsc::UnboundedReceiver<LiveChatStreamEvent>,
        sink: &dyn LiveChatEventSink,
        session_id: &str,
        row_key: &str,
    ) {
        while let Ok(ev) = rx.try_recv() {
            self.apply(ev, sink, session_id, row_key);
        }
    }

    fn build_partial_row(
        &self,
        row_key: &str,
        prompt: &str,
        model: &str,
        finish: &str,
        error: Option<String>,
    ) -> JobRow {
        JobRow {
            key: row_key.to_string(),
            prompt: prompt.to_string(),
            text: self.text.clone(),
            thinking: (!self.thinking.is_empty()).then(|| self.thinking.clone()),
            model: model.to_string(),
            finish: finish.to_string(),
            usage: TokenUsage::default(),
            error: error.map(|msg| json!(msg)),
            secs: Some(self.started.elapsed().as_secs()),
            files: Vec::new(),
        }
    }
}

fn validate_send_request(
    req: &SendLiveChatRequest,
) -> Result<(String, Vec<String>, Vec<String>), CoreError> {
    let spec = provider_spec(req.provider);
    if !spec.live_chat_ready {
        return Err(CoreError::Validation(format!(
            "Live-Chat ist für {} noch nicht verfügbar.",
            spec.display_name
        )));
    }
    if req.model.trim().is_empty() {
        return Err(CoreError::Validation(
            "Bitte zuerst ein Modell auswählen.".to_string(),
        ));
    }
    let cap = spec.max_output_tokens_batch;
    if req.max_out == 0 || req.max_out > cap {
        return Err(CoreError::Validation(format!(
            "Max. Ausgabe-Token muss zwischen 1 und {cap} liegen."
        )));
    }
    let prompt = req.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err(CoreError::Validation(
            "Bitte zuerst eine Nachricht eingeben.".to_string(),
        ));
    }
    let (names, paths) = prepare_files(req.provider, &req.file_paths)?;
    Ok((prompt, names, paths))
}

fn next_row_number(entry: &JobEntry) -> usize {
    let max_prompt = entry
        .prompts
        .keys()
        .map(|k| prompt_key_number(k))
        .max()
        .unwrap_or(0);
    let max_row = entry
        .rows
        .iter()
        .map(|r| prompt_key_number(&r.key))
        .max()
        .unwrap_or(0);
    (max_prompt.max(max_row) as usize) + 1
}

fn history_messages_from_rows(rows: &[JobRow], next_prompt: &str) -> Vec<LiveChatMessage> {
    let mut messages = Vec::new();
    for row in rows {
        if !row.prompt.trim().is_empty() {
            messages.push(LiveChatMessage {
                role: LiveChatRole::User,
                text: row.prompt.clone(),
            });
        }
        if !row.text.trim().is_empty() {
            messages.push(LiveChatMessage {
                role: LiveChatRole::Assistant,
                text: row.text.clone(),
            });
        }
    }
    messages.push(LiveChatMessage {
        role: LiveChatRole::User,
        text: next_prompt.to_string(),
    });
    messages
}

fn build_new_session_entry(
    req: &SendLiveChatRequest,
    file_names: Vec<String>,
    file_paths: Vec<String>,
    think: String,
) -> JobEntry {
    let mut prompts = std::collections::BTreeMap::new();
    let mut rows = Vec::new();
    for (idx, turn) in req.seed_turns.iter().enumerate() {
        let key = prompt_key(idx + 1);
        prompts.insert(key.clone(), turn.prompt.clone());
        rows.push(JobRow {
            key,
            prompt: turn.prompt.clone(),
            text: turn.text.clone(),
            thinking: turn.thinking.clone(),
            model: if turn.model.trim().is_empty() {
                req.model.trim().to_string()
            } else {
                turn.model.clone()
            },
            finish: "STOP".to_string(),
            usage: TokenUsage::default(),
            error: None,
            secs: None,
            files: Vec::new(),
        });
    }
    let clean_label = normalize_label_input(&req.label);
    let label = if clean_label.is_empty() {
        default_label(req.provider, ExecutionMode::LiveChat, &ZonedDateTime::now())
    } else {
        clean_label
    };
    JobEntry {
        name: format!("live/{}", Uuid::new_v4()),
        provider: req.provider,
        mode: ExecutionMode::LiveChat,
        label,
        model: req.model.trim().to_string(),
        files: file_names,
        file_paths,
        prompts,
        system: req.system.trim().to_string(),
        think,
        max_out: req.max_out,
        cache: None,
        code: None,
        interactions: None,
        description: None,
        created: ZonedDateTime::now()
            .strftime("%Y-%m-%dT%H:%M:%S")
            .to_string(),
        status: JobStatus::Running,
        provider_state: Some("streaming".to_string()),
        api_model: None,
        error: None,
        rows,
    }
}

fn enrich_completed_row(
    mut row: JobRow,
    task: &LiveChatTurnTask,
    acc: &StreamAccumulator,
) -> JobRow {
    row.key = task.row_key.clone();
    if row.prompt.is_empty() {
        row.prompt = task.prompt.clone();
    }
    if row.thinking.is_none() && !acc.thinking.is_empty() {
        row.thinking = Some(acc.thinking.clone());
    }
    row.secs = row.secs.or_else(|| Some(acc.started.elapsed().as_secs()));
    row
}

/// Koordiniert Streaming-Runden, Abbruchsignale und konsistente SQLite-Persistenz.
pub struct LiveChatRunner {
    store: Arc<Mutex<JobStore>>,
    factory: Arc<dyn LiveChatProviderFactory>,
    job_events: Arc<dyn JobEventSink>,
    chat_events: Arc<dyn LiveChatEventSink>,
    active: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

impl LiveChatRunner {
    pub fn new(
        store: Arc<Mutex<JobStore>>,
        factory: Arc<dyn LiveChatProviderFactory>,
        job_events: Arc<dyn JobEventSink>,
        chat_events: Arc<dyn LiveChatEventSink>,
    ) -> Self {
        Self {
            store,
            factory,
            job_events,
            chat_events,
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn lock_store(&self) -> Result<std::sync::MutexGuard<'_, JobStore>, CoreError> {
        self.store.lock().map_err(|_| {
            CoreError::Storage("Interner Sperrfehler beim Zugriff auf SQLite.".to_string())
        })
    }

    async fn create_provider(
        &self,
        provider: Provider,
    ) -> Result<Arc<dyn LiveChatProvider>, CoreError> {
        let factory = Arc::clone(&self.factory);
        tokio::task::spawn_blocking(move || factory.create_live_chat(provider))
            .await
            .map_err(|err| CoreError::Provider {
                provider: provider.display_name().to_string(),
                message: format!(
                    "Hintergrundaufgabe beim Erzeugen des Live-Chat-Anbieters abgebrochen: {err}"
                ),
            })?
    }

    fn ensure_not_streaming(&self, session_id: &str) -> Result<(), CoreError> {
        let active = self.active.lock().map_err(|_| {
            CoreError::Storage("Interner Sperrfehler beim Live-Chat-Status.".to_string())
        })?;
        if active.contains_key(session_id) {
            return Err(CoreError::Validation(
                "In diesem Live-Chat läuft bereits eine Antwort. Bitte erst abbrechen oder warten."
                    .to_string(),
            ));
        }
        Ok(())
    }

    fn register_cancel_channel(
        &self,
        session_id: &str,
    ) -> Result<watch::Receiver<bool>, CoreError> {
        let (tx, rx) = watch::channel(false);
        let mut active = self.active.lock().map_err(|_| {
            CoreError::Storage("Interner Sperrfehler beim Live-Chat-Status.".to_string())
        })?;
        active.insert(session_id.to_string(), tx);
        Ok(rx)
    }

    /// Validiert eine Chat-Nachricht, legt bzw. aktualisiert die SQLite-Sitzung und liefert das Stream-Handle.
    pub async fn start_turn(
        &self,
        req: SendLiveChatRequest,
    ) -> Result<LiveChatTurnTask, CoreError> {
        let (prompt, file_names, file_paths) = validate_send_request(&req)?;
        if let Some(ref existing_id) = req.session_id {
            self.ensure_not_streaming(existing_id)?;
        }
        let provider = self.create_provider(req.provider).await?;
        let think = Some(req.think.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Standard")
            .to_string();

        let (entry, row_key, messages) =
            self.prepare_session_entry(&req, &prompt, &file_names, &file_paths, &think)?;
        let session_id = entry.name.clone();
        let cancel_rx = self.register_cancel_channel(&session_id)?;
        self.job_events.emit(JobEvent::Updated {
            name: session_id.clone(),
            previous_name: None,
            status: JobStatus::Running,
        });

        Ok(LiveChatTurnTask {
            session_id,
            row_key,
            provider,
            file_paths,
            file_names,
            request: LiveChatRequest {
                model: entry.model,
                system: entry.system,
                files: Vec::new(),
                messages,
                thinking_effort: Some(think),
                max_output_tokens: entry.max_out,
            },
            prompt,
            cancel_rx,
        })
    }

    fn prepare_session_entry(
        &self,
        req: &SendLiveChatRequest,
        prompt: &str,
        file_names: &[String],
        file_paths: &[String],
        think: &str,
    ) -> Result<(JobEntry, String, Vec<LiveChatMessage>), CoreError> {
        let mut store = self.lock_store()?;
        let mut entry = match req.session_id.as_deref() {
            Some(id) => {
                let mut existing = store.get_job(id)?.ok_or_else(|| {
                    CoreError::Validation(format!("Live-Chat „{id}“ wurde nicht gefunden."))
                })?;
                if existing.mode != ExecutionMode::LiveChat {
                    return Err(CoreError::Validation(
                        "Dieser Eintrag ist kein Live-Chat.".to_string(),
                    ));
                }
                if existing.provider != req.provider {
                    return Err(CoreError::Validation(
                        "Der Anbieter einer bestehenden Live-Chat-Sitzung kann nicht gewechselt werden. Starte dafür einen neuen Chat.".to_string(),
                    ));
                }
                existing.model = req.model.trim().to_string();
                existing.system = req.system.trim().to_string();
                existing.think = think.to_string();
                existing.max_out = req.max_out;
                existing.files = file_names.to_vec();
                existing.file_paths = file_paths.to_vec();
                existing.status = JobStatus::Running;
                existing.provider_state = Some("streaming".to_string());
                existing.error = None;
                existing
            }
            None => build_new_session_entry(
                req,
                file_names.to_vec(),
                file_paths.to_vec(),
                think.to_string(),
            ),
        };
        let row_key = prompt_key(next_row_number(&entry));
        let messages = history_messages_from_rows(&entry.rows, prompt);
        entry.prompts.insert(row_key.clone(), prompt.to_string());
        store.upsert_job(&entry)?;
        Ok((entry, row_key, messages))
    }

    /// Bricht einen laufenden Stream sofort ab; gibt `true` zurück, wenn ein aktiver Stream getroffen wurde.
    pub fn cancel(&self, session_id: &str) -> bool {
        let Ok(active) = self.active.lock() else {
            return false;
        };
        if let Some(tx) = active.get(session_id) {
            let _ = tx.send(true);
            true
        } else {
            false
        }
    }

    /// Führt Datei-Uploads und SSE-Streaming im Hintergrund aus und speichert das Endergebnis atomar.
    pub async fn stream_turn(self: Arc<Self>, mut task: LiveChatTurnTask) {
        let _guard = ActiveStreamGuard {
            active: Arc::clone(&self.active),
            session_id: task.session_id.clone(),
        };
        let mut acc = StreamAccumulator::new();

        if *task.cancel_rx.borrow() {
            self.finish_cancelled(&task, &acc);
            return;
        }

        let uploaded = match self.upload_files(&mut task, &mut acc).await {
            Ok(Some(files)) => files,
            Ok(None) => {
                self.finish_cancelled(&task, &acc);
                return;
            }
            Err(err) => {
                self.finish_failed(&task, &acc, err.to_string());
                return;
            }
        };
        task.request.files = uploaded;

        self.run_sse_stream(&mut task, &mut acc).await;
    }

    async fn upload_files(
        &self,
        task: &mut LiveChatTurnTask,
        _acc: &mut StreamAccumulator,
    ) -> Result<Option<Vec<UploadedFile>>, CoreError> {
        let total = task.file_paths.len();
        let mut uploaded = Vec::with_capacity(total);
        for (idx, path_str) in task.file_paths.iter().enumerate() {
            let name = task
                .file_names
                .get(idx)
                .cloned()
                .unwrap_or_else(|| path_str.clone());
            self.chat_events.emit(LiveChatEvent::Progress {
                session_id: task.session_id.clone(),
                step: format!("Lade Datei {}/{total} hoch: {name}", idx + 1),
            });
            let bytes = tokio::select! {
                biased;
                _ = task.cancel_rx.changed() => return Ok(None),
                res = tokio::fs::read(Path::new(path_str)) => res?,
            };
            let (_kind, mime) = classify_file(&name)?;
            let file = tokio::select! {
                biased;
                _ = task.cancel_rx.changed() => return Ok(None),
                res = task.provider.upload_file(&name, &bytes, mime) => res?,
            };
            uploaded.push(file);
        }
        Ok(Some(uploaded))
    }

    async fn run_sse_stream(&self, task: &mut LiveChatTurnTask, acc: &mut StreamAccumulator) {
        let (tx, mut rx) = mpsc::unbounded_channel::<LiveChatStreamEvent>();
        let stream_fut = task.provider.send_message_stream(task.request.clone(), tx);
        tokio::pin!(stream_fut);

        let mut rx_open = true;
        let stream_res = loop {
            tokio::select! {
                biased;
                _ = task.cancel_rx.changed() => {
                    acc.drain(&mut rx, self.chat_events.as_ref(), &task.session_id, &task.row_key);
                    self.finish_cancelled(task, acc);
                    return;
                }
                maybe_ev = rx.recv(), if rx_open => {
                    match maybe_ev {
                        Some(ev) => acc.apply(ev, self.chat_events.as_ref(), &task.session_id, &task.row_key),
                        None => rx_open = false,
                    }
                }
                res = &mut stream_fut => {
                    break res;
                }
            }
        };

        acc.drain(
            &mut rx,
            self.chat_events.as_ref(),
            &task.session_id,
            &task.row_key,
        );
        self.finalize_stream_outcome(task, acc, stream_res);
    }

    fn finalize_stream_outcome(
        &self,
        task: &LiveChatTurnTask,
        acc: &mut StreamAccumulator,
        stream_res: Result<(), CoreError>,
    ) {
        match (stream_res, acc.completed_row.take()) {
            (Ok(()), Some(row)) => {
                self.finish_completed(task, enrich_completed_row(row, task, acc))
            }
            (Ok(()), None) => {
                let msg = acc
                    .failed_message
                    .clone()
                    .unwrap_or_else(|| "Der Stream endete ohne Abschlussmeldung.".to_string());
                self.finish_failed(task, acc, msg);
            }
            (Err(err), _) => {
                let msg = acc
                    .failed_message
                    .clone()
                    .unwrap_or_else(|| err.to_string());
                self.finish_failed(task, acc, msg);
            }
        }
    }

    fn persist_turn_row(
        &self,
        session_id: &str,
        row: &JobRow,
        status: JobStatus,
        provider_state: &str,
        job_error: Option<serde_json::Value>,
    ) {
        let Ok(mut store) = self.lock_store() else {
            return;
        };
        let Ok(Some(mut entry)) = store.get_job(session_id) else {
            return;
        };
        entry.rows.retain(|r| r.key != row.key);
        entry.rows.push(row.clone());
        crate::records::sort_rows(&mut entry.rows);
        entry.status = status;
        entry.provider_state = Some(provider_state.to_string());
        entry.error = job_error;
        let _ = store.upsert_job(&entry);
    }

    fn finish_completed(&self, task: &LiveChatTurnTask, row: JobRow) {
        let status = if row.error.is_some() && row.text.trim().is_empty() {
            JobStatus::Failed
        } else {
            JobStatus::Succeeded
        };
        self.persist_turn_row(&task.session_id, &row, status, "completed", None);
        self.chat_events.emit(LiveChatEvent::Completed {
            session_id: task.session_id.clone(),
            row_key: task.row_key.clone(),
            row: Box::new(row),
        });
        self.job_events.emit(JobEvent::Updated {
            name: task.session_id.clone(),
            previous_name: None,
            status,
        });
    }

    fn finish_cancelled(&self, task: &LiveChatTurnTask, acc: &StreamAccumulator) {
        let row = acc.build_partial_row(
            &task.row_key,
            &task.prompt,
            &task.request.model,
            "CANCELLED",
            None,
        );
        self.persist_turn_row(
            &task.session_id,
            &row,
            JobStatus::Cancelled,
            "cancelled",
            None,
        );
        self.chat_events.emit(LiveChatEvent::Cancelled {
            session_id: task.session_id.clone(),
            row_key: task.row_key.clone(),
            row: Box::new(row),
        });
        self.job_events.emit(JobEvent::Updated {
            name: task.session_id.clone(),
            previous_name: None,
            status: JobStatus::Cancelled,
        });
    }

    fn finish_failed(&self, task: &LiveChatTurnTask, acc: &StreamAccumulator, raw_msg: String) {
        let message = mask_secrets(&raw_msg);
        let row = acc.build_partial_row(
            &task.row_key,
            &task.prompt,
            &task.request.model,
            "FAILED",
            Some(message.clone()),
        );
        self.persist_turn_row(
            &task.session_id,
            &row,
            JobStatus::Failed,
            "failed",
            Some(json!({ "message": message })),
        );
        self.chat_events.emit(LiveChatEvent::Failed {
            session_id: task.session_id.clone(),
            row_key: task.row_key.clone(),
            row: Box::new(row),
            message,
        });
        self.job_events.emit(JobEvent::Updated {
            name: task.session_id.clone(),
            previous_name: None,
            status: JobStatus::Failed,
        });
    }

    /// Markiert beim App-Start unterbrochene Live-Chat-Streams konsistent als abgebrochen.
    pub fn recover_interrupted(&self) -> Result<usize, CoreError> {
        let mut store = self.lock_store()?;
        let running = store.jobs_with_status(JobStatus::Running)?;
        let mut recovered = 0usize;
        for mut entry in running {
            if entry.mode != ExecutionMode::LiveChat {
                continue;
            }
            entry.status = JobStatus::Cancelled;
            entry.provider_state = Some("interrupted".to_string());
            entry.error = Some(json!({ "message": INTERRUPTED_CHAT_MESSAGE }));
            store.upsert_job(&entry)?;
            recovered += 1;
        }
        Ok(recovered)
    }
}
