//! Tauri-v2-Host und IPC-Commands für AI Batch Rusty UI.

mod jobs;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aibui_core::{
    AppPaths, ArtifactStore, DEFAULT_NAME_MODEL, DEFAULT_NAME_THINK, DefaultProviderFactory,
    EFFORTS_AS_OF, ImportReport, JobEntry, JobRow, JobRunner, JobStore, KeyStatus,
    ModelPricingOverview, NAME_SOURCE_CHARS, NAME_THINK_LEVELS, POLL_INTERVAL, PRICES_AS_OF,
    PriceBook, Provider, ProviderSpec, SecretStore, SharedJobStoreCache, SystemSecretStore,
    estimate_run_cost, file_stem, model_pricing_overview, provider_specs, read_price_file,
    validate_files_for_provider,
};
use chrono::Local;
use serde::Serialize;
use tauri::{Manager, State};

use crate::jobs::{
    TauriEventSink, cancel_job, continue_job_conversation, delete_job, generate_job_label,
    poll_job_now, reuse_job_inputs, start_job, update_job_details,
};

/// Gemeinsamer Anwendungszustand im Tauri-Host.
pub struct AppState {
    pub paths: AppPaths,
    pub store: Arc<Mutex<JobStore>>,
    pub secrets: SystemSecretStore,
    pub prices: PriceBook,
}

#[derive(Debug, Serialize)]
pub struct AppInfoDto {
    pub version: String,
    pub config_dir: String,
    pub data_dir: String,
    pub prices_file: String,
    pub db_file: String,
    pub prices_as_of: String,
    pub efforts_as_of: String,
    pub price_problems: Vec<String>,
    pub default_name_model: &'static str,
    pub default_name_think: &'static str,
    pub name_think_levels: Vec<&'static str>,
    pub name_source_chars: usize,
    pub runtime_mode: &'static str,
}

#[derive(Debug, Serialize)]
pub struct ModelItemDto {
    pub name: String,
    pub best: bool,
    pub custom: bool,
    pub efforts: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct JobEntryDto {
    pub name: String,
    pub provider: Provider,
    pub mode: aibui_core::ExecutionMode,
    pub label: String,
    pub file_stem: String,
    pub model: String,
    pub files: Vec<String>,
    pub file_paths: Vec<String>,
    pub prompts: BTreeMap<String, String>,
    pub system: String,
    pub think: String,
    pub max_out: u32,
    pub cache: Option<bool>,
    pub code: Option<bool>,
    pub description: Option<String>,
    pub created: String,
    pub status: aibui_core::JobStatus,
    pub provider_state: Option<String>,
    pub error: Option<serde_json::Value>,
    pub estimated_total_usd: Option<String>,
    pub rows: Vec<JobRow>,
}

fn format_date_tuple(date: (i32, u32, u32)) -> String {
    format!("{:02}.{:02}.{:04}", date.2, date.1, date.0)
}

#[tauri::command]
fn app_info(state: State<'_, AppState>) -> AppInfoDto {
    AppInfoDto {
        version: env!("CARGO_PKG_VERSION").to_string(),
        config_dir: state.paths.config_dir.display().to_string(),
        data_dir: state.paths.data_dir.display().to_string(),
        prices_file: state.paths.prices_file.display().to_string(),
        db_file: state.paths.db_file.display().to_string(),
        prices_as_of: format_date_tuple(PRICES_AS_OF),
        efforts_as_of: format_date_tuple(EFFORTS_AS_OF),
        price_problems: state.prices.problems.clone(),
        default_name_model: DEFAULT_NAME_MODEL,
        default_name_think: DEFAULT_NAME_THINK,
        name_think_levels: NAME_THINK_LEVELS.to_vec(),
        name_source_chars: NAME_SOURCE_CHARS,
        runtime_mode: "tauri",
    }
}

#[tauri::command]
fn list_providers() -> Vec<ProviderSpec> {
    provider_specs()
}

#[tauri::command]
fn list_models(provider: Provider, state: State<'_, AppState>) -> Vec<ModelItemDto> {
    let today = Local::now().date_naive();
    state
        .prices
        .selectable_models(provider, today)
        .into_iter()
        .map(|spec| ModelItemDto {
            custom: state.prices.is_custom(provider, &spec.name),
            name: spec.name,
            best: spec.best,
            efforts: spec.efforts,
        })
        .collect()
}

#[tauri::command]
fn model_pricing(
    provider: Provider,
    model: String,
    state: State<'_, AppState>,
) -> Option<ModelPricingOverview> {
    let today = Local::now().date_naive();
    model_pricing_overview(&state.prices, provider, &model, today)
}

#[tauri::command]
fn validate_files(provider: Provider, filenames: Vec<String>) -> Vec<String> {
    validate_files_for_provider(provider, &filenames)
}

pub(crate) fn job_to_dto(prices: &PriceBook, job: JobEntry) -> JobEntryDto {
    let estimated_total_usd =
        estimate_run_cost(prices, &job).map(|est| est.total_usd.round_dp(4).to_string());
    let stem = file_stem(&job.label);
    JobEntryDto {
        name: job.name,
        provider: job.provider,
        mode: job.mode,
        label: job.label,
        file_stem: stem,
        model: job.model,
        files: job.files,
        file_paths: job.file_paths,
        prompts: job.prompts,
        system: job.system,
        think: job.think,
        max_out: job.max_out,
        cache: job.cache,
        code: job.code,
        description: job.description,
        created: job.created,
        status: job.status,
        provider_state: job.provider_state,
        error: job.error,
        estimated_total_usd,
        rows: job.rows,
    }
}

#[tauri::command]
fn list_jobs(
    search: Option<String>,
    state: State<'_, AppState>,
) -> Result<Vec<JobEntryDto>, String> {
    let store = state
        .store
        .lock()
        .map_err(|_| "Interner Sperrfehler beim Zugriff auf SQLite.".to_string())?;
    let jobs = store
        .list_jobs(search.as_deref())
        .map_err(|err| err.to_string())?;

    Ok(jobs
        .into_iter()
        .map(|job| job_to_dto(&state.prices, job))
        .collect())
}

#[tauri::command]
fn get_api_key_statuses(state: State<'_, AppState>) -> Vec<KeyStatus> {
    Provider::ALL
        .into_iter()
        .map(|provider| state.secrets.key_status(provider))
        .collect()
}

#[tauri::command]
fn set_api_key(
    provider: Provider,
    value: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    state
        .secrets
        .set_api_key(provider, &value)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn delete_api_key(provider: Provider, state: State<'_, AppState>) -> Result<(), String> {
    state
        .secrets
        .delete_api_key(provider)
        .map_err(|err| err.to_string())
}

#[tauri::command]
fn import_legacy_jobs(path: String, state: State<'_, AppState>) -> Result<ImportReport, String> {
    let target = PathBuf::from(path.trim());
    let mut store = state
        .store
        .lock()
        .map_err(|_| "Interner Sperrfehler beim Zugriff auf SQLite.".to_string())?;
    store
        .import_legacy_json(&target)
        .map_err(|err| err.to_string())
}

/// Startet die Tauri-v2-Desktop-Anwendung.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let paths = AppPaths::resolve().expect("Anwendungspfade konnten nicht ermittelt werden");
    paths
        .ensure_dirs()
        .expect("Anwendungsverzeichnisse konnten nicht angelegt werden");
    let _log_report = aibui_core::logging::init_logging(&paths.logs_dir);

    let price_file = read_price_file(&paths.prices_file);
    let prices = PriceBook::from_price_file(price_file);
    let store = Arc::new(Mutex::new(
        JobStore::open(&paths.db_file).expect("SQLite-Datenbank konnte nicht geöffnet werden"),
    ));
    let data_dir = paths.data_dir.clone();

    let app_state = AppState {
        paths,
        store: Arc::clone(&store),
        secrets: SystemSecretStore,
        prices,
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .setup(move |app| {
            let cache = Arc::new(SharedJobStoreCache::new(Arc::clone(&store)));
            let factory = Arc::new(DefaultProviderFactory::new(
                SystemSecretStore,
                cache,
                data_dir.clone(),
            ));
            let sink = Arc::new(TauriEventSink::new(app.handle().clone()));
            let runner = Arc::new(JobRunner::new(
                Arc::clone(&store),
                factory,
                sink,
                ArtifactStore::new(data_dir),
            ));
            if let Err(err) = runner.recover_interrupted() {
                tracing::warn!(error = %err, "Unterbrochene Starts konnten nicht bereinigt werden");
            }
            app.manage(Arc::clone(&runner));
            tauri::async_runtime::spawn(runner.run_polling_loop(POLL_INTERVAL));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            list_providers,
            list_models,
            model_pricing,
            validate_files,
            list_jobs,
            get_api_key_statuses,
            set_api_key,
            delete_api_key,
            import_legacy_jobs,
            start_job,
            cancel_job,
            delete_job,
            poll_job_now,
            reuse_job_inputs,
            continue_job_conversation,
            update_job_details,
            generate_job_label,
        ])
        .run(tauri::generate_context!())
        .expect("Fehler beim Starten von AI Batch Rusty UI");
}
