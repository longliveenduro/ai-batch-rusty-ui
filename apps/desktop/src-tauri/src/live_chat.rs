//! Tauri-Events und IPC-Commands für Live-/Streaming-Chat (Meilenstein M4).

use std::path::Path;
use std::sync::Arc;

use aibui_core::{
    LiveChatEvent, LiveChatEventSink, LiveChatRunner, LiveChatSeed, LiveChatTurnTask,
    RetryLiveChatRequest, SendLiveChatRequest, StartedLiveChatTurn, live_chat_seed_from_job,
};
use tauri::{AppHandle, Emitter, State};

use crate::jobs::load_job_entry;
use crate::{AppState, JobEntryDto, job_to_dto};

/// Name des Tauri-Events für Live-Chat-Streaming-Deltas und Abschlussmeldungen.
pub const LIVE_CHAT_EVENT_NAME: &str = "live-chat-event";

/// Leitet [`LiveChatEvent`]-Meldungen an alle Listener im Svelte-WebView weiter.
pub struct TauriLiveChatEventSink<R: tauri::Runtime = tauri::Wry>(AppHandle<R>);

impl<R: tauri::Runtime> TauriLiveChatEventSink<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self(app)
    }
}

impl<R: tauri::Runtime> LiveChatEventSink for TauriLiveChatEventSink<R> {
    fn emit(&self, event: LiveChatEvent) {
        if let Err(err) = self.0.emit(LIVE_CHAT_EVENT_NAME, event) {
            tracing::warn!(error = %err, "Live-Chat-Event konnte nicht zugestellt werden");
        }
    }
}

fn spawn_live_chat_task(
    task: LiveChatTurnTask,
    runner: &Arc<LiveChatRunner>,
) -> StartedLiveChatTurn {
    let started = StartedLiveChatTurn {
        session_id: task.session_id.clone(),
        row_key: task.row_key.clone(),
    };
    let runner_arc = Arc::clone(runner);
    tauri::async_runtime::spawn(runner_arc.stream_turn(task));
    started
}

/// Validiert eine Live-Chat-Nachricht, speichert sie in SQLite und startet den SSE-Stream asynchron.
#[tauri::command]
pub async fn send_live_chat_message(
    request: SendLiveChatRequest,
    runner: State<'_, Arc<LiveChatRunner>>,
) -> Result<StartedLiveChatTurn, String> {
    let task = runner
        .start_turn(request)
        .await
        .map_err(|err| err.to_string())?;
    Ok(spawn_live_chat_task(task, runner.inner()))
}

/// Streamt die letzte Runde einer bestehenden Live-Chat-Sitzung erneut (Retry in-place).
#[tauri::command]
pub async fn retry_live_chat_turn(
    request: RetryLiveChatRequest,
    runner: State<'_, Arc<LiveChatRunner>>,
) -> Result<StartedLiveChatTurn, String> {
    let task = runner
        .start_retry_turn(request)
        .await
        .map_err(|err| err.to_string())?;
    Ok(spawn_live_chat_task(task, runner.inner()))
}

/// Bricht einen laufenden Live-Chat-Stream zuverlässig ab und sichert den bisherigen Stand.
#[tauri::command]
pub fn cancel_live_chat(
    session_id: String,
    runner: State<'_, Arc<LiveChatRunner>>,
) -> Result<bool, String> {
    Ok(runner.cancel(&session_id))
}

/// Bereitet einen neuen Live-Chat aus einer Antwortzeile eines gespeicherten Jobs vor.
#[tauri::command]
pub fn prepare_live_chat_from_row(
    name: String,
    row_key: String,
    state: State<'_, AppState>,
) -> Result<LiveChatSeed, String> {
    let entry = load_job_entry(state.inner(), &name)?;
    live_chat_seed_from_job(&entry, &row_key, Path::is_file).ok_or_else(|| {
        "Für diese Zeile liegt noch keine Antwort zum Starten eines Live-Chats vor.".to_string()
    })
}

/// Lädt einen einzelnen gespeicherten Eintrag (Batch, Hintergrund oder Live-Chat) samt Zeilen.
#[tauri::command]
pub fn get_job(name: String, state: State<'_, AppState>) -> Result<JobEntryDto, String> {
    let entry = load_job_entry(state.inner(), &name)?;
    Ok(job_to_dto(&state.prices, entry))
}
