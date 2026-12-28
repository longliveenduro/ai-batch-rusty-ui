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
use crate::jobs::factory::{JobNamer, ProviderFactory};
use crate::jobs::policy::{MAX_POLL_ERRORS, PollAction, poll_outcome};
use crate::jobs::start::{PreparedStart, StartJobRequest, placeholder_entry, prepare_start};
use crate::logging::mask_secrets;
use crate::naming::{
    AutoNameConfig, LabelChoice, clean_name, naming_source, normalize_description_input,
    normalize_label_input, resolve_auto_name_config,
};
use crate::provider::{
    BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest, ExecutionMode, Provider,
    UploadedFile, classify_file,
};
use crate::records::{JobEntry, JobStatus, keyed_prompts, ordered_prompts, sort_rows};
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

/// Übernimmt das Ergebnis einer Statusabfrage in den gespeicherten Eintrag.
fn merge_poll_result(current: &mut JobEntry, result: BatchPollResult) {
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
}

/// Protokolliert Wechsel des Anbieter-Status (z. B. `PENDING` → `RUNNING`).
fn log_provider_state_change(before: &JobEntry, after: &JobEntry) {
    if before.provider_state == after.provider_state {
        return;
    }
    tracing::info!(
        job = %after.name,
        from = ?before.provider_state,
        to = ?after.provider_state,
        status = after.status.as_str(),
        "Anbieter-Status geändert"
    );
}

/// Thread-sicherer Cache für erzeugte Anbieter-Clients mit Generationszähler gegen
/// Race-Conditions bei gleichzeitiger Invalidierung während `spawn_blocking`.
#[derive(Default)]
struct ProviderCache {
    clients: HashMap<Provider, Arc<dyn BatchProvider>>,
    generations: HashMap<Provider, u64>,
}

impl ProviderCache {
    fn lookup(&self, provider: Provider) -> (Option<Arc<dyn BatchProvider>>, u64) {
        let client = self.clients.get(&provider).map(Arc::clone);
        let generation = self.generations.get(&provider).copied().unwrap_or(0);
        (client, generation)
    }

    fn store_if_current(
        &mut self,
        provider: Provider,
        generation: u64,
        client: Arc<dyn BatchProvider>,
    ) -> Arc<dyn BatchProvider> {
        let current = self.generations.get(&provider).copied().unwrap_or(0);
        if current != generation {
            return client;
        }
        Arc::clone(self.clients.entry(provider).or_insert(client))
    }

    fn invalidate(&mut self, provider: Provider) {
        self.clients.remove(&provider);
        let generation = self.generations.entry(provider).or_insert(0);
        *generation = generation.wrapping_add(1);
    }
}

/// Zentraler Koordinator für Job-Start, Polling-Schleife und Verlaufsaktionen.
pub struct JobRunner {
    store: Arc<Mutex<JobStore>>,
    factory: Arc<dyn ProviderFactory>,
    events: Arc<dyn JobEventSink>,
    artifacts: ArtifactStore,
    provider_cache: Mutex<ProviderCache>,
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
            provider_cache: Mutex::new(ProviderCache::default()),
            poll_errors: Mutex::new(HashMap::new()),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Verwirft den gecachten Anbieter-Client für `provider` (z. B. nach dem Speichern,
    /// Ändern oder Löschen eines API-Keys), sodass der nächste Aufruf einen neuen Client baut.
    pub fn invalidate_provider(&self, provider: Provider) {
        if let Ok(mut cache) = self.provider_cache.lock() {
            cache.invalidate(provider);
        }
    }

    fn lookup_cached_provider(&self, provider: Provider) -> (Option<Arc<dyn BatchProvider>>, u64) {
        self.provider_cache
            .lock()
            .map(|cache| cache.lookup(provider))
            .unwrap_or((None, 0))
    }

    fn store_cached_provider(
        &self,
        provider: Provider,
        generation: u64,
        client: Arc<dyn BatchProvider>,
    ) -> Arc<dyn BatchProvider> {
        match self.provider_cache.lock() {
            Ok(mut cache) => cache.store_if_current(provider, generation, client),
            Err(_) => client,
        }
    }

    async fn get_or_create_provider(
        &self,
        provider: Provider,
    ) -> Result<Arc<dyn BatchProvider>, CoreError> {
        let (cached, generation) = self.lookup_cached_provider(provider);
        if let Some(client) = cached {
            return Ok(client);
        }
        let client = self.create_provider(provider).await?;
        Ok(self.store_cached_provider(provider, generation, client))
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

    async fn resolve_start_label(
        &self,
        placeholder: &str,
        prepared: &PreparedStart,
    ) -> LabelChoice {
        let fallback = prepared.label.clone();
        if prepared.label_was_typed || !prepared.auto_name {
            return LabelChoice {
                label: fallback,
                generated: false,
                warning: None,
            };
        }
        match self.create_namer().await {
            Ok(None) => LabelChoice {
                label: fallback,
                generated: false,
                warning: None,
            },
            Err(err) => {
                let reason = mask_secrets(&err.to_string());
                tracing::warn!(fallback = %fallback, error = %reason, "Auto-Naming-Client nicht verfügbar");
                LabelChoice {
                    label: fallback,
                    generated: false,
                    warning: Some(format!(
                        "Der Name ließ sich nicht aus dem Prompt erzeugen ({reason})."
                    )),
                }
            }
            Ok(Some(namer)) => {
                self.emit_progress(placeholder, "Erzeuge den Namen …");
                namer
                    .choose_job_label(
                        "",
                        prepared.provider,
                        prepared.mode,
                        &prepared.prompts,
                        true,
                        &prepared.name_config,
                    )
                    .await
            }
        }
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
        let provider = self.get_or_create_provider(prepared.provider).await?;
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
            Ok((final_entry, label_choice)) => {
                if let Err(err) = self.finish_submit(&placeholder, final_entry, label_choice) {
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
    ) -> Result<(JobEntry, LabelChoice), CoreError> {
        let uploaded = self
            .upload_all_files(placeholder, prepared, provider, step)
            .await?;
        let label_choice = self.resolve_start_label(placeholder, prepared).await;
        *step = "Starte".to_string();
        self.emit_progress(placeholder, "Starte …");
        let start_req = BatchStartRequest {
            label: label_choice.label.clone(),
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
        entry.label = label_choice.label.clone();
        entry.interactions = handle.interactions;
        entry.prompts = if handle.prompts.is_empty() {
            keyed_prompts(&prepared.prompts)
        } else {
            handle.prompts
        };
        entry.status = JobStatus::Running;
        Ok((entry, label_choice))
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

    fn finish_submit(
        &self,
        placeholder: &str,
        mut final_entry: JobEntry,
        label_choice: LabelChoice,
    ) -> Result<(), CoreError> {
        let mut store = self.lock_store()?;
        if let Some(existing) = store.get_job(placeholder)? {
            final_entry.created = existing.created;
            final_entry.description = existing.description;
        }
        store.replace_job(placeholder, &final_entry)?;
        drop(store);
        tracing::info!(job = %final_entry.name, provider = final_entry.provider.display_name(), "Job gestartet");
        let final_name = final_entry.name.clone();
        self.events.emit(JobEvent::Updated {
            name: final_name.clone(),
            previous_name: Some(placeholder.to_string()),
            status: JobStatus::Running,
        });
        if label_choice.generated || label_choice.warning.is_some() {
            self.events.emit(JobEvent::LabelChosen {
                name: final_name,
                previous_name: Some(placeholder.to_string()),
                label: label_choice.label,
                generated: label_choice.generated,
                warning: label_choice.warning,
            });
        }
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
        if entry.status != JobStatus::Running || entry.mode == ExecutionMode::LiveChat {
            return Ok(());
        }
        let provider = match self.get_or_create_provider(entry.provider).await {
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
        merge_poll_result(&mut current, result);
        let changed = current != before;
        if changed {
            store.upsert_job(&current)?;
        }
        drop(store);
        self.clear_error(name);
        log_provider_state_change(&before, &current);
        self.events.emit(JobEvent::Polled {
            name: current.name.clone(),
            status: current.status,
            provider_state: current.provider_state.clone().unwrap_or_default(),
        });
        if changed {
            self.events.emit(JobEvent::Updated {
                name: current.name.clone(),
                previous_name: None,
                status: current.status,
            });
        }
        self.emit_finished_if_terminal(&before, &current);
        Ok(())
    }

    fn emit_finished_if_terminal(&self, before: &JobEntry, after: &JobEntry) {
        if before.status != JobStatus::Running || !after.status.is_terminal() {
            return;
        }
        self.events.emit(JobEvent::Finished {
            name: after.name.clone(),
            label: after.label.clone(),
            provider: after.provider,
            mode: after.mode,
            status: after.status,
        });
    }

    /// Fragt alle laufenden Jobs einmal ab (Anbieter-Clients werden über Abfragezyklen wiederverwendet).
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
        let mut failed_providers: HashMap<Provider, CoreError> = HashMap::new();
        for entry in running {
            self.poll_one_cached(&entry, &mut failed_providers).await;
        }
    }

    async fn poll_one_cached(
        &self,
        entry: &JobEntry,
        failed_providers: &mut HashMap<Provider, CoreError>,
    ) {
        if self.error_count(&entry.name) >= MAX_POLL_ERRORS || entry.mode == ExecutionMode::LiveChat
        {
            return;
        }
        if let Some(err) = failed_providers.get(&entry.provider) {
            self.record_poll_error(&entry.name, err);
            return;
        }
        match self.get_or_create_provider(entry.provider).await {
            Ok(provider) => {
                let _ = self
                    .poll_entry_with_provider(entry.clone(), provider.as_ref(), false)
                    .await;
            }
            Err(err) => {
                self.record_poll_error(&entry.name, &err);
                failed_providers.insert(entry.provider, err);
            }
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
        if entry.mode == ExecutionMode::LiveChat {
            return Err(CoreError::Validation(
                "Live-Chats werden direkt in der Chat-Ansicht abgebrochen.".to_string(),
            ));
        }
        if entry.status != JobStatus::Running {
            return Err(CoreError::Validation(
                "Nur laufende Jobs können abgebrochen werden.".to_string(),
            ));
        }
        let provider = self.get_or_create_provider(entry.provider).await?;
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

    fn load_editable_job(&self, name: &str) -> Result<JobEntry, CoreError> {
        let entry = self
            .lock_store()?
            .get_job(name)?
            .ok_or_else(|| CoreError::Validation(format!("Job „{name}“ wurde nicht gefunden.")))?;
        if entry.status == JobStatus::Submitting {
            return Err(CoreError::Validation(
                "Der Start läuft noch – Name und Beschreibung lassen sich gleich danach bearbeiten."
                    .to_string(),
            ));
        }
        Ok(entry)
    }

    /// Aktualisiert Titel und Beschreibung eines gespeicherten Jobs (leerer Titel behält den alten Wert).
    pub fn update_job_details(
        &self,
        name: &str,
        label: &str,
        description: &str,
    ) -> Result<JobEntry, CoreError> {
        let mut entry = self.load_editable_job(name)?;
        let clean_label = normalize_label_input(label);
        let final_label = if clean_label.is_empty() {
            entry.label.clone()
        } else {
            clean_label
        };
        let final_description = normalize_description_input(description);
        let store = self.lock_store()?;
        if !store.update_job_details(name, &final_label, final_description.as_deref())? {
            return Err(CoreError::Validation(format!(
                "Job „{name}“ wurde nicht gefunden."
            )));
        }
        drop(store);
        entry.label = final_label;
        entry.description = final_description;
        self.events.emit(JobEvent::Updated {
            name: entry.name.clone(),
            previous_name: None,
            status: entry.status,
        });
        Ok(entry)
    }

    async fn require_namer(&self) -> Result<Arc<dyn JobNamer>, CoreError> {
        match self.create_namer().await {
            Ok(Some(namer)) => Ok(namer),
            Ok(None) => Err(CoreError::Validation(
                "Für das Erzeugen fehlt der Gemini API-Key (Tab „Import & Einstellungen“)."
                    .to_string(),
            )),
            Err(err) => {
                let reason = mask_secrets(&err.to_string());
                tracing::warn!(error = %reason, "Auto-Naming-Client nicht verfügbar");
                Err(CoreError::Provider {
                    provider: "Gemini".to_string(),
                    message: format!("Der Name ließ sich nicht aus dem Prompt erzeugen: {reason}"),
                })
            }
        }
    }

    async fn request_generated_title(
        &self,
        prompts: &[String],
        config: &AutoNameConfig,
    ) -> Result<String, CoreError> {
        if naming_source(prompts).is_empty() {
            return Err(CoreError::Validation(
                "Für diesen Eintrag liegt kein Prompt-Text zum Benennen vor.".to_string(),
            ));
        }
        let namer = self.require_namer().await?;
        let raw = namer
            .generate_job_name(prompts, config)
            .await
            .map_err(|err| {
                let reason = mask_secrets(&err.to_string());
                tracing::warn!(error = %reason, "Nachträgliches Auto-Naming fehlgeschlagen");
                CoreError::Provider {
                    provider: "Gemini".to_string(),
                    message: format!("Der Name ließ sich nicht aus dem Prompt erzeugen: {reason}"),
                }
            })?;
        let cleaned = clean_name(&raw);
        if cleaned.is_empty() {
            return Err(CoreError::Provider {
                provider: "Gemini".to_string(),
                message: "Der Name ließ sich nicht aus dem Prompt erzeugen: Das Modell hat keinen Namen geliefert.".to_string(),
            });
        }
        Ok(cleaned)
    }

    /// Erzeugt nachträglich einen Titel aus den Prompts eines Eintrags und speichert nur den Titel.
    pub async fn generate_job_label(
        &self,
        name: &str,
        name_model: &str,
        name_think: &str,
    ) -> Result<JobEntry, CoreError> {
        let entry = self.load_editable_job(name)?;
        let prompts = ordered_prompts(&entry.prompts);
        let config = resolve_auto_name_config(name_model, name_think);
        let title = self.request_generated_title(&prompts, &config).await?;
        let store = self.lock_store()?;
        if !store.update_job_label(name, &title)? {
            return Err(CoreError::Validation(format!(
                "Job „{name}“ wurde nicht gefunden."
            )));
        }
        let updated = store
            .get_job(name)?
            .ok_or_else(|| CoreError::Validation(format!("Job „{name}“ wurde nicht gefunden.")))?;
        drop(store);
        self.events.emit(JobEvent::Updated {
            name: updated.name.clone(),
            previous_name: None,
            status: updated.status,
        });
        Ok(updated)
    }
}
