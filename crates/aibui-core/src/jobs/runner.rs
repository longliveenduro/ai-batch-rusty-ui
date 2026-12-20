//! Persistenter Job-Runner für asynchronen Start, Tokio-Polling, Abbruch und Löschen.
//!
//! Alle SQLite-Sperren (`std::sync::Mutex`) werden strikt vor jedem `.await` freigegeben.
//! Blockierende Factory-Aufrufe (z. B. GNOME Keyring) laufen über `tokio::task::spawn_blocking`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use crate::CoreError;
use crate::artifacts::ArtifactStore;
use crate::jobs::events::{JobEvent, JobEventSink};
use crate::jobs::factory::ProviderFactory;
use crate::jobs::policy::{MAX_POLL_ERRORS, PollAction, poll_outcome};
use crate::jobs::start::{PreparedStart, StartJobRequest, placeholder_entry, prepare_start};
use crate::logging::mask_secrets;
use crate::provider::{
    BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest, Provider, UploadedFile,
    classify_file,
};
use crate::records::{JobEntry, JobStatus, keyed_prompts, sort_rows};
use crate::storage::JobStore;

const INTERRUPTED_MESSAGE: &str = "Der Start wurde durch das Beenden der App unterbrochen. „Eingaben übernehmen“ holt die Eingaben zurück.";

/// Rückgabe von [`JobRunner::start`] für den anschließenden Hintergrund-Upload/Submit.
pub struct StartedJob {
    pub placeholder: String,
    pub prepared: PreparedStart,
    pub provider: Arc<dyn BatchProvider>,
}

/// Drop-Guard, der einen laufenden Poll-Namen sicher aus `in_flight` entfernt.
struct InFlightGuard {
    in_flight: Arc<Mutex<HashSet<String>>>,
    name: String,
}

impl InFlightGuard {
    fn try_acquire(in_flight: &Arc<Mutex<HashSet<String>>>, name: &str) -> Option<Self> {
        let mut set = in_flight.lock().ok()?;
        if !set.insert(name.to_string()) {
            return None;
        }
        Some(Self {
            in_flight: Arc::clone(in_flight),
            name: name.to_string(),
        })
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = self.in_flight.lock() {
            set.remove(&self.name);
        }
    }
}

/// Zentraler Koordinator für Job-Start, Polling-Schleife und Verlaufsaktionen.
pub struct JobRunner {
    store: Arc<Mutex<JobStore>>,
    factory: Arc<dyn ProviderFactory>,
    events: Arc<dyn JobEventSink>,
    artifacts: ArtifactStore,
    poll_errors: Mutex<HashMap<String, u32>>,
    in_flight: Arc<Mutex<HashSet<String>>>,
}

impl JobRunner {
    pub fn new(
        store: Arc<Mutex<JobStore>>,
        factory: Arc<dyn ProviderFactory>,
        events: Arc<dyn JobEventSink>,
        artifacts: ArtifactStore,
    ) -> Self {
        Self {
            store,
            factory,
            events,
            artifacts,
            poll_errors: Mutex::new(HashMap::new()),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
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
    ) -> Result<Arc<dyn BatchProvider>, CoreError> {
        let factory = Arc::clone(&self.factory);
        tokio::task::spawn_blocking(move || factory.create(provider))
            .await
            .map_err(|err| CoreError::Provider {
                provider: provider.display_name().to_string(),
                message: format!(
                    "Hintergrundaufgabe beim Erzeugen des Anbieters abgebrochen: {err}"
                ),
            })?
    }

    fn emit_progress(&self, name: &str, step: &str) {
        self.events.emit(JobEvent::Progress {
            name: name.to_string(),
            step: step.to_string(),
        });
    }

    fn error_count(&self, name: &str) -> u32 {
        self.poll_errors
            .lock()
            .ok()
            .and_then(|map| map.get(name).copied())
            .unwrap_or(0)
    }

    fn clear_error(&self, name: &str) {
        if let Ok(mut map) = self.poll_errors.lock() {
            map.remove(name);
        }
    }

    fn record_poll_error(&self, name: &str, error: &CoreError) {
        let prev = self.error_count(name);
        let outcome = poll_outcome(prev, Some(error));
        if let Ok(mut map) = self.poll_errors.lock() {
            map.insert(name.to_string(), outcome.errors);
        }
        let gave_up = outcome.action == PollAction::GiveUp;
        let message = mask_secrets(&error.to_string());
        tracing::warn!(
            job = name,
            errors = outcome.errors,
            gave_up,
            error = %message,
            "Statusabfrage fehlgeschlagen"
        );
        self.events.emit(JobEvent::PollError {
            name: name.to_string(),
            errors: outcome.errors,
            gave_up,
            message,
        });
    }

    /// Validiert eine Startanfrage, prüft den API-Key und legt den lokalen Platzhalter an.
    pub async fn start(&self, req: StartJobRequest) -> Result<StartedJob, CoreError> {
        let prepared = prepare_start(req)?;
        let provider = self.create_provider(prepared.provider).await?;
        let entry = placeholder_entry(&prepared);
        let placeholder = entry.name.clone();
        self.lock_store()?.upsert_job(&entry)?;
        self.events.emit(JobEvent::Updated {
            name: placeholder.clone(),
            previous_name: None,
            status: JobStatus::Submitting,
        });
        Ok(StartedJob {
            placeholder,
            prepared,
            provider,
        })
    }

    /// Führt Upload und Submission im Hintergrund aus und ersetzt den Platzhalter atomar.
    pub async fn submit(self: Arc<Self>, started: StartedJob) {
        let placeholder = started.placeholder;
        let mut step = "Bereite Anfragen vor".to_string();
        match self
            .upload_and_start(
                &placeholder,
                &started.prepared,
                started.provider.as_ref(),
                &mut step,
            )
            .await
        {
            Ok(final_entry) => {
                if let Err(err) = self.finish_submit(&placeholder, final_entry) {
                    self.mark_submit_failed(&placeholder, "Speichern in SQLite", &err);
                }
            }
            Err(err) => self.mark_submit_failed(&placeholder, &step, &err),
        }
    }

    async fn upload_and_start(
        &self,
        placeholder: &str,
        prepared: &PreparedStart,
        provider: &dyn BatchProvider,
        step: &mut String,
    ) -> Result<JobEntry, CoreError> {
        let uploaded = self
            .upload_all_files(placeholder, prepared, provider, step)
            .await?;
        *step = "Starte".to_string();
        self.emit_progress(placeholder, "Starte …");
        let start_req = BatchStartRequest {
            label: prepared.label.clone(),
            model: prepared.model.clone(),
            mode: prepared.mode,
            system: prepared.system.clone(),
            files: uploaded,
            prompts: prepared.prompts.clone(),
            thinking_effort: Some(prepared.think.clone()),
            max_output_tokens: prepared.max_out,
            enable_prompt_cache: prepared.cache.unwrap_or(false),
            enable_code_execution: prepared.code.unwrap_or(false),
        };
        let handle = provider.start_batch(start_req).await?;
        let mut entry = placeholder_entry(prepared);
        entry.name = handle.job_name;
        entry.interactions = handle.interactions;
        entry.prompts = if handle.prompts.is_empty() {
            keyed_prompts(&prepared.prompts)
        } else {
            handle.prompts
        };
        entry.status = JobStatus::Running;
        Ok(entry)
    }

    async fn upload_all_files(
        &self,
        placeholder: &str,
        prepared: &PreparedStart,
        provider: &dyn BatchProvider,
        step: &mut String,
    ) -> Result<Vec<UploadedFile>, CoreError> {
        let total = prepared.file_paths.len();
        let mut uploaded = Vec::with_capacity(total);
        for (idx, path_str) in prepared.file_paths.iter().enumerate() {
            let name = prepared
                .files
                .get(idx)
                .cloned()
                .unwrap_or_else(|| path_str.clone());
            *step = format!("Datei hochladen ({}/{total}): {name}", idx + 1);
            self.emit_progress(
                placeholder,
                &format!("Lade Datei {}/{total} hoch: {name}", idx + 1),
            );
            let bytes = tokio::fs::read(Path::new(path_str)).await?;
            let (_kind, mime) = classify_file(&name)?;
            uploaded.push(provider.upload_file(&name, &bytes, mime).await?);
        }
        Ok(uploaded)
    }

    fn finish_submit(&self, placeholder: &str, mut final_entry: JobEntry) -> Result<(), CoreError> {
        let mut store = self.lock_store()?;
        if let Some(existing) = store.get_job(placeholder)? {
            final_entry.created = existing.created;
        }
        store.replace_job(placeholder, &final_entry)?;
        drop(store);
        tracing::info!(job = %final_entry.name, provider = final_entry.provider.display_name(), "Job gestartet");
        self.events.emit(JobEvent::Updated {
            name: final_entry.name,
            previous_name: Some(placeholder.to_string()),
            status: JobStatus::Running,
        });
        Ok(())
    }

    fn mark_submit_failed(&self, placeholder: &str, step: &str, err: &CoreError) {
        let clean_err = mask_secrets(&err.to_string());
        let message = format!("Start fehlgeschlagen bei „{step}“: {clean_err}");
        tracing::error!(job = placeholder, step, error = %clean_err, "Job-Start fehlgeschlagen");
        if let Ok(mut store) = self.lock_store()
            && let Ok(Some(mut entry)) = store.get_job(placeholder)
        {
            entry.status = JobStatus::Failed;
            entry.error = Some(json!({ "message": message }));
            let _ = store.upsert_job(&entry);
        }
        self.events.emit(JobEvent::Updated {
            name: placeholder.to_string(),
            previous_name: None,
            status: JobStatus::Failed,
        });
    }

    /// Markiert beim App-Start unterbrochene `Submitting`-Platzhalter als fehlgeschlagen.
    pub fn recover_interrupted(&self) -> Result<usize, CoreError> {
        let mut store = self.lock_store()?;
        let stuck = store.jobs_with_status(JobStatus::Submitting)?;
        let count = stuck.len();
        for mut entry in stuck {
            entry.status = JobStatus::Failed;
            entry.error = Some(json!({ "message": INTERRUPTED_MESSAGE }));
            store.upsert_job(&entry)?;
        }
        Ok(count)
    }

    /// Fragt einen einzelnen laufenden Job ab (bei `manual = true` auch nach 3 Fehlern).
    pub async fn poll_job(&self, name: &str, manual: bool) -> Result<(), CoreError> {
        if !manual && self.error_count(name) >= MAX_POLL_ERRORS {
            return Ok(());
        }
        let Some(entry) = self.lock_store()?.get_job(name)? else {
            return Ok(());
        };
        if entry.status != JobStatus::Running {
            return Ok(());
        }
        let provider = match self.create_provider(entry.provider).await {
            Ok(p) => p,
            Err(err) => {
                self.record_poll_error(name, &err);
                return Err(err);
            }
        };
        self.poll_entry_with_provider(entry, provider.as_ref(), manual)
            .await
    }

    async fn poll_entry_with_provider(
        &self,
        entry: JobEntry,
        provider: &dyn BatchProvider,
        manual: bool,
    ) -> Result<(), CoreError> {
        let name = entry.name.clone();
        if !manual && self.error_count(&name) >= MAX_POLL_ERRORS {
            return Ok(());
        }
        let Some(_guard) = InFlightGuard::try_acquire(&self.in_flight, &name) else {
            return Ok(());
        };
        let handle = BatchJobHandle::from_job_entry(&entry);
        match provider.poll_batch(&handle).await {
            Ok(result) => {
                self.apply_poll_result(&name, result)?;
                Ok(())
            }
            Err(err) => {
                self.record_poll_error(&name, &err);
                Err(err)
            }
        }
    }

    fn apply_poll_result(&self, name: &str, result: BatchPollResult) -> Result<(), CoreError> {
        let mut store = self.lock_store()?;
        let Some(mut current) = store.get_job(name)? else {
            // Während der Abfrage gelöscht: nicht wieder anlegen.
            return Ok(());
        };
        let before = current.clone();
        current.status = result.status;
        current.provider_state = Some(result.provider_state);
        if let Some(mut rows) = result.rows {
            sort_rows(&mut rows);
            current.rows = rows;
        }
        current.error = result.error;
        if result.api_model.is_some() {
            current.api_model = result.api_model;
        }
        let changed = current != before;
        if changed {
            store.upsert_job(&current)?;
        }
        drop(store);
        self.clear_error(name);
        if changed {
            self.events.emit(JobEvent::Updated {
                name: current.name,
                previous_name: None,
                status: current.status,
            });
        }
        Ok(())
    }

    /// Fragt alle laufenden Jobs einmal ab (Provider wird je Anbieter nur einmal erzeugt).
    pub async fn poll_running_jobs(&self) {
        let running = match self
            .lock_store()
            .and_then(|s| s.jobs_with_status(JobStatus::Running))
        {
            Ok(jobs) => jobs,
            Err(err) => {
                tracing::error!(error = %err, "Laufende Jobs konnten nicht aus SQLite geladen werden");
                return;
            }
        };
        let mut cached: HashMap<Provider, Result<Arc<dyn BatchProvider>, CoreError>> =
            HashMap::new();
        for entry in running {
            self.poll_one_cached(&entry, &mut cached).await;
        }
    }

    async fn poll_one_cached(
        &self,
        entry: &JobEntry,
        cached: &mut HashMap<Provider, Result<Arc<dyn BatchProvider>, CoreError>>,
    ) {
        if self.error_count(&entry.name) >= MAX_POLL_ERRORS {
            return;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = cached.entry(entry.provider) {
            let res = self.create_provider(entry.provider).await;
            slot.insert(res);
        }
        match cached.get(&entry.provider) {
            Some(Ok(provider)) => {
                let _ = self
                    .poll_entry_with_provider(entry.clone(), provider.as_ref(), false)
                    .await;
            }
            Some(Err(err)) => self.record_poll_error(&entry.name, err),
            None => {}
        }
    }

    /// Persistente Tokio-Hintergrundschleife (erster Durchlauf sofort nach dem Start).
    pub async fn run_polling_loop(self: Arc<Self>, interval: Duration) {
        loop {
            self.poll_running_jobs().await;
            tokio::time::sleep(interval).await;
        }
    }

    /// Setzt den Fehlerzähler zurück und fragt den Job sofort erneut ab.
    pub async fn reset_and_poll(&self, name: &str) -> Result<(), CoreError> {
        self.clear_error(name);
        self.poll_job(name, true).await
    }

    /// Fordert den Abbruch beim Anbieter an und aktualisiert anschließend den Status.
    pub async fn cancel_job(&self, name: &str) -> Result<(), CoreError> {
        let entry = self
            .lock_store()?
            .get_job(name)?
            .ok_or_else(|| CoreError::Validation(format!("Job „{name}“ wurde nicht gefunden.")))?;
        if entry.status != JobStatus::Running {
            return Err(CoreError::Validation(
                "Nur laufende Jobs können abgebrochen werden.".to_string(),
            ));
        }
        let provider = self.create_provider(entry.provider).await?;
        let handle = BatchJobHandle::from_job_entry(&entry);
        provider.cancel_batch(&handle).await?;
        let _ = self.poll_job(name, true).await;
        Ok(())
    }

    /// Löscht einen Eintrag samt lokalen Artefakten (beim Anbieter bleibt alles bestehen).
    pub fn delete_job(&self, name: &str) -> Result<bool, CoreError> {
        let store = self.lock_store()?;
        if let Some(entry) = store.get_job(name)?
            && entry.status == JobStatus::Submitting
        {
            return Err(CoreError::Validation(
                "Der Start läuft noch und kann erst danach gelöscht werden.".to_string(),
            ));
        }
        let deleted = store.delete_job(name)?;
        drop(store);
        if deleted {
            self.artifacts.remove_artifacts(name);
            self.clear_error(name);
            self.events.emit(JobEvent::Removed {
                name: name.to_string(),
            });
        }
        Ok(deleted)
    }
}
