//! Persistenter Live-Chat-Runner mit Tokio-Channels, sofortigem Stream-Abbruch und SQLite-Speicherung.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::CoreError;
use crate::artifacts::ArtifactStore;
use crate::jobs::events::{JobEvent, JobEventSink};
use crate::jobs::factory::JobNamer;
use crate::jobs::start::prepare_files;
use crate::live_chat::LiveChatProviderFactory;
use crate::live_chat::seed::LiveChatSeedTurn;
use crate::logging::mask_secrets;
use crate::naming::{
    AutoNameConfig, LabelChoice, default_label, normalize_label_input, resolve_auto_name_config,
};
use crate::provider::{
    ExecutionMode, LiveChatMessage, LiveChatProvider, LiveChatRequest, LiveChatRole,
    LiveChatStreamEvent, Provider, UploadedFile, classify_file, provider_spec,
};
use crate::records::{
    JobEntry, JobRow, JobStatus, RowFile, TokenUsage, prompt_key, prompt_key_number,
};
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
    pub cache: bool,
    #[serde(default)]
    pub code: bool,
    #[serde(default)]
    pub seed_turns: Vec<LiveChatSeedTurn>,
    pub prompt: String,
    #[serde(default)]
    pub auto_name: bool,
    #[serde(default)]
    pub name_model: String,
    #[serde(default)]
    pub name_think: String,
}

/// Vom Frontend übergebene Daten zum erneuten Streamen der letzten Runde eines Live-Chats.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryLiveChatRequest {
    pub session_id: String,
    pub provider: Provider,
    pub model: String,
    pub system: String,
    pub file_paths: Vec<String>,
    pub think: String,
    pub max_out: u32,
    #[serde(default)]
    pub cache: bool,
    #[serde(default)]
    pub code: bool,
}

struct PendingAutoName {
    provider: Provider,
    prompt: String,
    fallback_label: String,
    config: AutoNameConfig,
}

/// Antwort von `start_turn` / `start_retry_turn` mit stabiler Sitzungs- und Runden-ID.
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
    auto_name: Option<PendingAutoName>,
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

struct TurnPersistMeta<'a> {
    status: JobStatus,
    provider_state: &'a str,
    job_error: Option<serde_json::Value>,
    container_update: Option<&'a Option<String>>,
}

struct StreamAccumulator {
    thinking: String,
    text: String,
    container_update: Option<Option<String>>,
    completed_row: Option<JobRow>,
    failed_message: Option<String>,
    started: Instant,
}

impl StreamAccumulator {
    fn new() -> Self {
        Self {
            thinking: String::new(),
            text: String::new(),
            container_update: None,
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
            LiveChatStreamEvent::Progress { step } => {
                sink.emit(LiveChatEvent::Progress {
                    session_id: session_id.to_string(),
                    step,
                });
            }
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
            LiveChatStreamEvent::ContainerUpdated { container_id } => {
                self.container_update = Some(container_id);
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
            replay_steps: Vec::new(),
        }
    }
}

fn validate_live_config(
    provider: Provider,
    model: &str,
    max_out: u32,
    file_paths: &[String],
    enable_code_execution: bool,
) -> Result<(Vec<String>, Vec<String>), CoreError> {
    let spec = provider_spec(provider);
    if !spec.live_chat_ready {
        return Err(CoreError::Validation(format!(
            "Live-Chat ist für {} noch nicht verfügbar.",
            spec.display_name
        )));
    }
    if model.trim().is_empty() {
        return Err(CoreError::Validation(
            "Bitte zuerst ein Modell auswählen.".to_string(),
        ));
    }
    let cap = spec.max_output_tokens_batch;
    if max_out == 0 || max_out > cap {
        return Err(CoreError::Validation(format!(
            "Max. Ausgabe-Token muss zwischen 1 und {cap} liegen."
        )));
    }
    let code_active = spec.supports_code_execution && enable_code_execution;
    prepare_files(provider, file_paths, code_active)
}

fn validate_send_request(
    req: &SendLiveChatRequest,
) -> Result<(String, Vec<String>, Vec<String>), CoreError> {
    let prompt = req.prompt.trim().to_string();
    if prompt.is_empty() {
        return Err(CoreError::Validation(
            "Bitte zuerst eine Nachricht eingeben.".to_string(),
        ));
    }
    let (names, paths) = validate_live_config(
        req.provider,
        &req.model,
        req.max_out,
        &req.file_paths,
        req.code,
    )?;
    Ok((prompt, names, paths))
}

fn normalize_think(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "Standard".to_string()
    } else {
        trimmed.to_string()
    }
}

fn load_live_session_for_update(
    store: &JobStore,
    session_id: &str,
    expected_provider: Provider,
) -> Result<JobEntry, CoreError> {
    let existing = store.get_job(session_id)?.ok_or_else(|| {
        CoreError::Validation(format!("Live-Chat „{session_id}“ wurde nicht gefunden."))
    })?;
    if existing.mode != ExecutionMode::LiveChat {
        return Err(CoreError::Validation(
            "Dieser Eintrag ist kein Live-Chat.".to_string(),
        ));
    }
    if existing.provider != expected_provider {
        return Err(CoreError::Validation(
            "Der Anbieter einer bestehenden Live-Chat-Sitzung kann nicht gewechselt werden. Starte dafür einen neuen Chat.".to_string(),
        ));
    }
    Ok(existing)
}

struct SessionSettings<'a> {
    model: &'a str,
    system: &'a str,
    think: &'a str,
    max_out: u32,
    cache: bool,
    code: bool,
    file_names: &'a [String],
    file_paths: &'a [String],
}

fn resolve_provider_flags(
    provider: Provider,
    cache: bool,
    code: bool,
) -> (Option<bool>, Option<bool>) {
    let spec = provider_spec(provider);
    (
        spec.prompt_cache_applies(ExecutionMode::LiveChat)
            .then_some(cache),
        spec.supports_code_execution.then_some(code),
    )
}

fn apply_session_settings(entry: &mut JobEntry, settings: SessionSettings<'_>) {
    let (cache, code) = resolve_provider_flags(entry.provider, settings.cache, settings.code);
    entry.model = settings.model.trim().to_string();
    entry.system = settings.system.trim().to_string();
    entry.think = settings.think.to_string();
    entry.max_out = settings.max_out;
    entry.cache = cache;
    entry.code = code;
    entry.files = settings.file_names.to_vec();
    entry.file_paths = settings.file_paths.to_vec();
    entry.status = JobStatus::Running;
    entry.provider_state = Some("streaming".to_string());
    entry.error = None;
}

fn latest_turn_key(entry: &JobEntry) -> Option<String> {
    entry
        .rows
        .iter()
        .map(|r| r.key.as_str())
        .chain(entry.prompts.keys().map(String::as_str))
        .max_by_key(|key| prompt_key_number(key))
        .map(ToOwned::to_owned)
}

fn resolve_retry_target(entry: &JobEntry) -> Result<(String, String, Vec<JobRow>), CoreError> {
    let row_key = latest_turn_key(entry).ok_or_else(|| {
        CoreError::Validation(
            "In diesem Live-Chat gibt es noch keine Runde zum Neu generieren.".to_string(),
        )
    })?;
    let prompt = entry
        .rows
        .iter()
        .find(|r| r.key == row_key)
        .map(|r| r.prompt.as_str())
        .filter(|p| !p.trim().is_empty())
        .or_else(|| entry.prompts.get(&row_key).map(String::as_str))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or_else(|| {
            CoreError::Validation(
                "Für die letzte Runde fehlt der Prompt-Text zum Neu generieren.".to_string(),
            )
        })?
        .to_string();
    let target_num = prompt_key_number(&row_key);
    let prior_rows = entry
        .rows
        .iter()
        .filter(|r| r.key != row_key && prompt_key_number(&r.key) <= target_num)
        .cloned()
        .collect();
    Ok((row_key, prompt, prior_rows))
}

fn build_pending_auto_name(
    req: &SendLiveChatRequest,
    prompt: &str,
    fallback_label: &str,
) -> Option<PendingAutoName> {
    let should_auto_name =
        req.session_id.is_none() && req.auto_name && normalize_label_input(&req.label).is_empty();
    should_auto_name.then(|| PendingAutoName {
        provider: req.provider,
        prompt: prompt.to_string(),
        fallback_label: fallback_label.to_string(),
        config: resolve_auto_name_config(&req.name_model, &req.name_think),
    })
}

fn append_missing_interrupted_rows(entry: &mut JobEntry) {
    let existing: HashSet<String> = entry.rows.iter().map(|r| r.key.clone()).collect();
    let missing: Vec<(String, String)> = entry
        .prompts
        .iter()
        .filter(|(key, _)| !existing.contains(*key))
        .map(|(key, prompt)| (key.clone(), prompt.clone()))
        .collect();
    if missing.is_empty() {
        return;
    }
    for (key, prompt) in missing {
        entry.rows.push(JobRow {
            key,
            prompt,
            text: String::new(),
            thinking: None,
            model: entry.model.clone(),
            finish: "CANCELLED".to_string(),
            usage: TokenUsage::default(),
            error: Some(json!(INTERRUPTED_CHAT_MESSAGE)),
            secs: None,
            files: Vec::new(),
            replay_steps: Vec::new(),
        });
    }
    crate::records::sort_rows(&mut entry.rows);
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
                replay_steps: Vec::new(),
            });
        }
        if !row.text.trim().is_empty() || !row.replay_steps.is_empty() {
            messages.push(LiveChatMessage {
                role: LiveChatRole::Assistant,
                text: row.text.clone(),
                replay_steps: row.replay_steps.clone(),
            });
        }
    }
    messages.push(LiveChatMessage {
        role: LiveChatRole::User,
        text: next_prompt.to_string(),
        replay_steps: Vec::new(),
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
            replay_steps: Vec::new(),
        });
    }
    let clean_label = normalize_label_input(&req.label);
    let label = if clean_label.is_empty() {
        default_label(req.provider, ExecutionMode::LiveChat, &ZonedDateTime::now())
    } else {
        clean_label
    };
    let (cache, code) = resolve_provider_flags(req.provider, req.cache, req.code);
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
        cache,
        code,
        interactions: None,
        description: None,
        created: ZonedDateTime::now()
            .strftime("%Y-%m-%dT%H:%M:%S")
            .to_string(),
        status: JobStatus::Running,
        provider_state: Some("streaming".to_string()),
        api_model: None,
        container_id: None,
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

fn require_non_empty_id<'a>(value: &'a str, label: &str) -> Result<&'a str, CoreError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(CoreError::Validation(format!(
            "{label} darf nicht leer sein."
        )));
    }
    Ok(trimmed)
}

fn find_artifact_in_entry(
    entry: &JobEntry,
    row_key: &str,
    file_id: &str,
) -> Result<RowFile, CoreError> {
    let row = entry
        .rows
        .iter()
        .find(|row| row.key == row_key)
        .ok_or_else(|| {
            CoreError::Validation(format!("Ergebniszeile „{row_key}“ wurde nicht gefunden."))
        })?;
    row.files
        .iter()
        .find(|file| file.id == file_id)
        .cloned()
        .ok_or_else(|| CoreError::Validation(format!("Artefakt „{file_id}“ wurde nicht gefunden.")))
}

fn merge_retried_file(existing: &RowFile, mut updated: RowFile) -> RowFile {
    updated.id = existing.id.clone();
    if updated.name.is_none() {
        updated.name = existing.name.clone();
    }
    updated.error = updated.error.map(|reason| mask_secrets(&reason));
    updated
}

/// Koordiniert Streaming-Runden, Abbruchsignale und konsistente SQLite-Persistenz.
pub struct LiveChatRunner {
    store: Arc<Mutex<JobStore>>,
    factory: Arc<dyn LiveChatProviderFactory>,
    job_events: Arc<dyn JobEventSink>,
    chat_events: Arc<dyn LiveChatEventSink>,
    artifacts: ArtifactStore,
    active: Arc<Mutex<HashMap<String, watch::Sender<bool>>>>,
}

impl LiveChatRunner {
    pub fn new(
        store: Arc<Mutex<JobStore>>,
        factory: Arc<dyn LiveChatProviderFactory>,
        job_events: Arc<dyn JobEventSink>,
        chat_events: Arc<dyn LiveChatEventSink>,
        artifacts: ArtifactStore,
    ) -> Self {
        Self {
            store,
            factory,
            job_events,
            chat_events,
            artifacts,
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

    async fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
        let factory = Arc::clone(&self.factory);
        tokio::task::spawn_blocking(move || factory.create_namer())
            .await
            .map_err(|err| CoreError::Provider {
                provider: "Gemini".to_string(),
                message: format!(
                    "Hintergrundaufgabe beim Erzeugen des Namensgenerators abgebrochen: {err}"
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

    fn build_turn_task(
        &self,
        entry: JobEntry,
        row_key: String,
        messages: Vec<LiveChatMessage>,
        provider: Arc<dyn LiveChatProvider>,
        prompt: String,
        auto_name: Option<PendingAutoName>,
    ) -> Result<LiveChatTurnTask, CoreError> {
        let session_id = entry.name.clone();
        let cancel_rx = self.register_cancel_channel(&session_id)?;
        let container_id = (entry.provider == Provider::Claude && entry.code.unwrap_or(false))
            .then(|| entry.container_id.clone())
            .flatten();
        self.job_events.emit(JobEvent::Updated {
            name: session_id.clone(),
            previous_name: None,
            status: JobStatus::Running,
        });
        Ok(LiveChatTurnTask {
            session_id: session_id.clone(),
            row_key: row_key.clone(),
            provider,
            file_paths: entry.file_paths,
            file_names: entry.files,
            request: LiveChatRequest {
                model: entry.model,
                system: entry.system,
                files: Vec::new(),
                messages,
                thinking_effort: Some(entry.think),
                max_output_tokens: entry.max_out,
                enable_prompt_cache: entry.cache.unwrap_or(false),
                enable_code_execution: entry.code.unwrap_or(false),
                artifact_entry: Some(session_id),
                artifact_row_key: Some(row_key),
                container_id,
            },
            prompt,
            cancel_rx,
            auto_name,
        })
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
        let think = normalize_think(&req.think);

        let (entry, row_key, messages) =
            self.prepare_session_entry(&req, &prompt, &file_names, &file_paths, &think)?;
        let auto_name = build_pending_auto_name(&req, &prompt, &entry.label);
        self.build_turn_task(entry, row_key, messages, provider, prompt, auto_name)
    }

    /// Validiert einen Retry-Auftrag für die letzte Runde einer Live-Chat-Sitzung und liefert das Stream-Handle.
    pub async fn start_retry_turn(
        &self,
        req: RetryLiveChatRequest,
    ) -> Result<LiveChatTurnTask, CoreError> {
        let (file_names, file_paths) = validate_live_config(
            req.provider,
            &req.model,
            req.max_out,
            &req.file_paths,
            req.code,
        )?;
        self.ensure_not_streaming(&req.session_id)?;
        let provider = self.create_provider(req.provider).await?;
        let think = normalize_think(&req.think);
        let (entry, row_key, prompt, messages) =
            self.prepare_retry_entry(&req, &file_names, &file_paths, &think)?;
        self.build_turn_task(entry, row_key, messages, provider, prompt, None)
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
                let mut existing = load_live_session_for_update(&store, id, req.provider)?;
                apply_session_settings(
                    &mut existing,
                    SessionSettings {
                        model: &req.model,
                        system: &req.system,
                        think,
                        max_out: req.max_out,
                        cache: req.cache,
                        code: req.code,
                        file_names,
                        file_paths,
                    },
                );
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

    fn prepare_retry_entry(
        &self,
        req: &RetryLiveChatRequest,
        file_names: &[String],
        file_paths: &[String],
        think: &str,
    ) -> Result<(JobEntry, String, String, Vec<LiveChatMessage>), CoreError> {
        let mut store = self.lock_store()?;
        let mut entry = load_live_session_for_update(&store, &req.session_id, req.provider)?;
        let (row_key, prompt, prior_rows) = resolve_retry_target(&entry)?;
        apply_session_settings(
            &mut entry,
            SessionSettings {
                model: &req.model,
                system: &req.system,
                think,
                max_out: req.max_out,
                cache: req.cache,
                code: req.code,
                file_names,
                file_paths,
            },
        );
        let messages = history_messages_from_rows(&prior_rows, &prompt);
        entry.prompts.insert(row_key.clone(), prompt.clone());
        store.upsert_job(&entry)?;
        Ok((entry, row_key, prompt, messages))
    }

    async fn run_auto_naming(&self, session_id: String, pending: PendingAutoName) {
        let namer = match self.create_namer().await {
            Ok(Some(namer)) => namer,
            Ok(None) => return,
            Err(err) => {
                let reason = mask_secrets(&err.to_string());
                tracing::warn!(
                    session = %session_id,
                    fallback = %pending.fallback_label,
                    error = %reason,
                    "Live-Chat-Auto-Naming-Client nicht verfügbar"
                );
                let warning =
                    format!("Der Name ließ sich nicht aus dem Prompt erzeugen ({reason}).");
                self.apply_auto_name_choice(
                    &session_id,
                    &pending.fallback_label,
                    LabelChoice {
                        label: pending.fallback_label.clone(),
                        generated: false,
                        warning: Some(warning),
                    },
                );
                return;
            }
        };
        let choice = namer
            .choose_job_label(
                "",
                pending.provider,
                ExecutionMode::LiveChat,
                &[pending.prompt],
                true,
                &pending.config,
            )
            .await;
        self.apply_auto_name_choice(&session_id, &pending.fallback_label, choice);
    }

    fn persist_auto_name_label(
        &self,
        session_id: &str,
        fallback_label: &str,
        choice: &LabelChoice,
    ) -> Option<(JobStatus, bool)> {
        let store = self.lock_store().ok()?;
        let entry = store.get_job(session_id).ok()??;
        if entry.label != fallback_label {
            return None;
        }
        if !choice.generated {
            return Some((entry.status, false));
        }
        store
            .update_job_label(session_id, &choice.label)
            .ok()
            .filter(|updated| *updated)
            .map(|_| (entry.status, true))
    }

    fn apply_auto_name_choice(&self, session_id: &str, fallback_label: &str, choice: LabelChoice) {
        let Some((status, updated)) =
            self.persist_auto_name_label(session_id, fallback_label, &choice)
        else {
            return;
        };
        if updated {
            self.job_events.emit(JobEvent::Updated {
                name: session_id.to_string(),
                previous_name: None,
                status,
            });
        }
        if updated || choice.warning.is_some() {
            let label = if updated {
                choice.label
            } else {
                fallback_label.to_string()
            };
            self.job_events.emit(JobEvent::LabelChosen {
                name: session_id.to_string(),
                previous_name: None,
                label,
                generated: updated,
                warning: choice.warning,
            });
        }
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
        if let Some(pending) = task.auto_name.take() {
            let runner = Arc::clone(&self);
            let session_id = task.session_id.clone();
            tokio::spawn(async move {
                runner.run_auto_naming(session_id, pending).await;
            });
        }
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
                self.finish_completed(task, enrich_completed_row(row, task, acc), acc)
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

    fn persist_turn_row(&self, session_id: &str, row: &JobRow, meta: TurnPersistMeta<'_>) {
        let Ok(mut store) = self.lock_store() else {
            return;
        };
        let Ok(Some(mut entry)) = store.get_job(session_id) else {
            return;
        };
        entry.rows.retain(|r| r.key != row.key);
        entry.rows.push(row.clone());
        crate::records::sort_rows(&mut entry.rows);
        entry.status = meta.status;
        entry.provider_state = Some(meta.provider_state.to_string());
        entry.error = meta.job_error;
        if let Some(next_container) = meta.container_update {
            entry.container_id = next_container.clone();
        }
        let _ = store.upsert_job(&entry);
    }

    fn finish_completed(&self, task: &LiveChatTurnTask, row: JobRow, acc: &StreamAccumulator) {
        let status = if row.error.is_some() && row.text.trim().is_empty() && row.files.is_empty() {
            JobStatus::Failed
        } else {
            JobStatus::Succeeded
        };
        self.persist_turn_row(
            &task.session_id,
            &row,
            TurnPersistMeta {
                status,
                provider_state: "completed",
                job_error: None,
                container_update: acc.container_update.as_ref(),
            },
        );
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
            TurnPersistMeta {
                status: JobStatus::Cancelled,
                provider_state: "cancelled",
                job_error: None,
                container_update: acc.container_update.as_ref(),
            },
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
            TurnPersistMeta {
                status: JobStatus::Failed,
                provider_state: "failed",
                job_error: Some(json!({ "message": message })),
                container_update: acc.container_update.as_ref(),
            },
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

    fn load_retryable_artifact(
        &self,
        job_name: &str,
        row_key: &str,
        file_id: &str,
    ) -> Result<(JobEntry, RowFile), CoreError> {
        let entry = self.lock_store()?.get_job(job_name)?.ok_or_else(|| {
            CoreError::Validation(format!("Job „{job_name}“ wurde nicht gefunden."))
        })?;
        if entry.provider != Provider::Claude {
            return Err(CoreError::Validation(format!(
                "Gezieltes Nachladen einzelner Artefakte wird nur für Claude-Dateien unterstützt (nicht für {}).",
                entry.provider.display_name()
            )));
        }
        let file = find_artifact_in_entry(&entry, row_key, file_id)?;
        Ok((entry, file))
    }

    fn is_valid_saved_file(&self, file: &RowFile) -> bool {
        file.path.is_some()
            && file.error.is_none()
            && self.artifacts.resolve_artifact_file(file).is_some()
    }

    fn find_cached_artifact(
        &self,
        job_name: &str,
        row_key: &str,
        existing: &RowFile,
    ) -> Option<(RowFile, bool)> {
        if self.is_valid_saved_file(existing) {
            return Some((existing.clone(), false));
        }
        self.artifacts
            .saved_artifact(job_name, row_key, &existing.id)
            .map(|saved| (saved, true))
    }

    fn persist_retried_file(
        &self,
        job_name: &str,
        row_key: &str,
        status: JobStatus,
        file: &RowFile,
    ) -> Result<(), CoreError> {
        let updated = self
            .lock_store()?
            .update_row_file(job_name, row_key, file)?;
        if !updated {
            return Err(CoreError::Validation(format!(
                "Artefakt „{}“ wurde nicht gefunden.",
                file.id
            )));
        }
        self.job_events.emit(JobEvent::Updated {
            name: job_name.to_string(),
            previous_name: None,
            status,
        });
        Ok(())
    }

    /// Lädt eine einzelne fehlgeschlagene Claude-Datei gezielt nach und aktualisiert `row_files` atomar.
    ///
    /// Bereits lokal gespeicherte Dateien werden ohne Netzwerk- oder Keyring-Zugriff geliefert.
    pub async fn retry_artifact_download(
        &self,
        job_name: &str,
        row_key: &str,
        file_id: &str,
    ) -> Result<RowFile, CoreError> {
        let job_name = require_non_empty_id(job_name, "Job-Name")?;
        let row_key = require_non_empty_id(row_key, "Zeilenschlüssel")?;
        let file_id = require_non_empty_id(file_id, "Datei-ID")?;
        self.ensure_not_streaming(job_name)?;
        let (entry, existing) = self.load_retryable_artifact(job_name, row_key, file_id)?;
        if let Some((cached, needs_persist)) =
            self.find_cached_artifact(job_name, row_key, &existing)
        {
            if needs_persist {
                self.persist_retried_file(job_name, row_key, entry.status, &cached)?;
            }
            return Ok(cached);
        }
        let provider = self.create_provider(entry.provider).await?;
        let downloaded = provider
            .download_artifact(job_name, row_key, file_id)
            .await?;
        let merged = merge_retried_file(&existing, downloaded);
        self.persist_retried_file(job_name, row_key, entry.status, &merged)?;
        Ok(merged)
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
            append_missing_interrupted_rows(&mut entry);
            store.upsert_job(&entry)?;
            recovered += 1;
        }
        Ok(recovered)
    }
}
