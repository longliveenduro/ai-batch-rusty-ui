//! Tauri-Events und IPC-Commands für Job-Start, Polling und Verlaufsaktionen.

use std::path::Path;
use std::sync::Arc;

use aibui_core::{
    JobEntry, JobEvent, JobEventSink, JobRunner, ReusedInputs, StartJobRequest,
    continue_conversation, reuse_inputs,
};
use tauri::{AppHandle, Emitter, State};

use crate::{AppState, JobEntryDto, job_to_dto};

/// Name des Tauri-Events für Live-Updates aus dem Hintergrund-Runner.
pub const JOB_EVENT_NAME: &str = "job-event";

/// Leitet [`JobEvent`]-Meldungen an alle Listener im Svelte-WebView weiter.
pub struct TauriEventSink<R: tauri::Runtime = tauri::Wry>(AppHandle<R>);

impl<R: tauri::Runtime> TauriEventSink<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self(app)
    }
}

impl<R: tauri::Runtime> JobEventSink for TauriEventSink<R> {
    fn emit(&self, event: JobEvent) {
        if let Err(err) = self.0.emit(JOB_EVENT_NAME, event) {
            tracing::warn!(error = %err, "Tauri-Event konnte nicht zugestellt werden");
        }
    }
}

pub(crate) fn load_job_entry(state: &AppState, name: &str) -> Result<JobEntry, String> {
    let store = state
        .store
        .lock()
        .map_err(|_| "Interner Sperrfehler beim Zugriff auf SQLite.".to_string())?;
    store
        .get_job(name)
        .map_err(|err| err.to_string())?
        .ok_or_else(|| format!("Job „{name}“ wurde nicht gefunden."))
}

/// Validiert einen neuen Lauf, speichert den lokalen Platzhalter und startet Upload + Submission asynchron.
#[tauri::command]
pub async fn start_job(
    request: StartJobRequest,
    runner: State<'_, Arc<JobRunner>>,
) -> Result<String, String> {
    let started = runner.start(request).await.map_err(|err| err.to_string())?;
    let placeholder = started.placeholder.clone();
    let runner_arc = Arc::clone(runner.inner());
    tauri::async_runtime::spawn(runner_arc.submit(started));
    Ok(placeholder)
}

/// Fordert den Abbruch eines laufenden Jobs beim Anbieter an.
#[tauri::command]
pub async fn cancel_job(name: String, runner: State<'_, Arc<JobRunner>>) -> Result<(), String> {
    runner
        .cancel_job(&name)
        .await
        .map_err(|err| err.to_string())
}

/// Löscht einen Eintrag samt zugehöriger lokaler Artefakte aus SQLite.
#[tauri::command]
pub fn delete_job(name: String, runner: State<'_, Arc<JobRunner>>) -> Result<bool, String> {
    runner.delete_job(&name).map_err(|err| err.to_string())
}

/// Setzt den Fehlerzähler zurück und fragt den Job sofort erneut beim Anbieter ab.
#[tauri::command]
pub async fn poll_job_now(name: String, runner: State<'_, Arc<JobRunner>>) -> Result<(), String> {
    runner
        .reset_and_poll(&name)
        .await
        .map_err(|err| err.to_string())
}

/// Übernimmt Prompts, Einstellungen und vorhandene Dateipfade eines Jobs ins Formular.
#[tauri::command]
pub fn reuse_job_inputs(name: String, state: State<'_, AppState>) -> Result<ReusedInputs, String> {
    let entry = load_job_entry(state.inner(), &name)?;
    Ok(reuse_inputs(&entry, Path::is_file))
}

/// Übernimmt den Gesprächsverlauf bis einschließlich `row_key` ins Formular.
#[tauri::command]
pub fn continue_job_conversation(
    name: String,
    row_key: String,
    state: State<'_, AppState>,
) -> Result<ReusedInputs, String> {
    let entry = load_job_entry(state.inner(), &name)?;
    continue_conversation(&entry, &row_key, Path::is_file)
        .ok_or_else(|| "Für diese Zeile liegt noch keine Antwort zum Fortsetzen vor.".to_string())
}

/// Speichert Titel und Beschreibung eines Jobs in SQLite (leerer Titel behält den bisherigen Wert).
#[tauri::command]
pub fn update_job_details(
    name: String,
    label: String,
    description: String,
    state: State<'_, AppState>,
    runner: State<'_, Arc<JobRunner>>,
) -> Result<JobEntryDto, String> {
    let updated = runner
        .update_job_details(&name, &label, &description)
        .map_err(|err| err.to_string())?;
    Ok(job_to_dto(&state.prices, updated))
}

/// Erzeugt nachträglich einen Titel aus den Prompts des Eintrags (ohne die Beschreibung zu ändern).
#[tauri::command]
pub async fn generate_job_label(
    name: String,
    name_model: String,
    name_think: String,
    state: State<'_, AppState>,
    runner: State<'_, Arc<JobRunner>>,
) -> Result<JobEntryDto, String> {
    let updated = runner
        .generate_job_label(&name, &name_model, &name_think)
        .await
        .map_err(|err| err.to_string())?;
    Ok(job_to_dto(&state.prices, updated))
}
