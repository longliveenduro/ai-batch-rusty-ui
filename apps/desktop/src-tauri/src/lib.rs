//! Tauri-v2-Host und IPC-Commands für AI Batch Rusty UI.

mod artifacts;
mod drive;
mod jobs;
mod live_chat;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aibui_core::{
    APP_VERSION, AppPaths, ArtifactStore, DEFAULT_NAME_MODEL, DEFAULT_NAME_THINK,
    DefaultLiveChatProviderFactory, DefaultProviderFactory, DriveConfig, DriveService,
    EFFORTS_AS_OF, ExecutionMode, FinishNotice, ImportReport, JobEntry, JobRow, JobRunner,
    JobStore, KeyStatus, LiveChatRunner, ModelPricingOverview, NAME_SOURCE_CHARS,
    NAME_THINK_LEVELS, POLL_INTERVAL, PRICES_AS_OF, PriceBook, Provider, ProviderSpec, RowFile,
    SecretStore, SharedJobStoreCache, SystemSecretStore, TokenUsage, XdgBrowserOpener,
    estimate_run_cost, file_stem, finish_notice, model_pricing_overview, provider_specs,
    read_price_file, validate_files_for_provider_with_options,
};
use jiff::ZonedDateTime;
use serde::Serialize;
use tauri::{Manager, State};

pub use crate::artifacts::{ArtifactPreviewDto, SystemOpener, XdgSystemOpener};
use crate::artifacts::{
    export_job_markdown, open_artifact, read_artifact_preview, retry_artifact_download,
    save_artifact_as,
};
pub use crate::drive::{DefaultDriveBackend, DriveBackend};
use crate::drive::{
    drive_connect, drive_disconnect, drive_discover_credentials, drive_import_files,
    drive_install_credentials, drive_install_credentials_json, drive_install_credentials_pair,
    drive_list_files, drive_open_setup_page, drive_remove_credentials, drive_status,
};
pub use crate::jobs::{JOB_EVENT_NAME, TauriEventSink};
use crate::jobs::{
    cancel_job, continue_job_conversation, delete_job, generate_job_label, poll_job_now,
    reuse_job_inputs, start_job, update_job_details,
};
pub use crate::live_chat::{LIVE_CHAT_EVENT_NAME, TauriLiveChatEventSink};
use crate::live_chat::{
    cancel_live_chat, get_job, prepare_live_chat_from_row, retry_live_chat_turn,
    send_live_chat_message,
};

/// Gemeinsamer Anwendungszustand im Tauri-Host.
pub struct AppState {
    pub paths: AppPaths,
    pub store: Arc<Mutex<JobStore>>,
    pub secrets: Arc<dyn SecretStore>,
    pub prices: PriceBook,
    pub opener: Arc<dyn SystemOpener>,
}

#[derive(Debug, Serialize)]
pub struct AppInfoDto {
    pub version: String,
    pub config_dir: String,
    pub data_dir: String,
    pub prices_file: String,
    pub credentials_file: String,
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
    pub default_effort: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct JobRowDto {
    pub key: String,
    pub prompt: String,
    pub text: String,
    pub thinking: Option<String>,
    pub model: String,
    pub finish: String,
    pub finish_notice: Option<FinishNotice>,
    pub usage: TokenUsage,
    pub error: Option<serde_json::Value>,
    pub secs: Option<u64>,
    pub files: Vec<RowFile>,
}

#[derive(Debug, Serialize)]
pub struct JobEntryDto {
    pub name: String,
    pub provider: Provider,
    pub mode: ExecutionMode,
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
    pub rows_usd: BTreeMap<String, String>,
    pub comparison_label: Option<String>,
    pub comparison_usd: Option<String>,
    pub rows: Vec<JobRowDto>,
}

#[derive(Default)]
struct CostBreakdown {
    estimated_total_usd: Option<String>,
    rows_usd: BTreeMap<String, String>,
    comparison_label: Option<String>,
    comparison_usd: Option<String>,
}

fn job_cost_breakdown(prices: &PriceBook, job: &JobEntry) -> CostBreakdown {
    if job.rows.is_empty() {
        return CostBreakdown::default();
    }
    let Some(est) = estimate_run_cost(prices, job) else {
        return CostBreakdown::default();
    };
    CostBreakdown {
        estimated_total_usd: Some(est.total_usd.round_dp(6).to_string()),
        rows_usd: est.rows_usd,
        comparison_label: est.comparison_label,
        comparison_usd: est.comparison_usd,
    }
}

fn row_to_dto(row: JobRow, provider: Provider, mode: ExecutionMode) -> JobRowDto {
    let notice = finish_notice(&row.finish, provider, mode);
    JobRowDto {
        key: row.key,
        prompt: row.prompt,
        text: row.text,
        thinking: row.thinking,
        model: row.model,
        finish: row.finish,
        finish_notice: notice,
        usage: row.usage,
        error: row.error,
        secs: row.secs,
        files: row.files,
    }
}

fn format_date_tuple(date: (i32, u32, u32)) -> String {
    format!("{:02}.{:02}.{:04}", date.2, date.1, date.0)
}

#[tauri::command]
fn app_info(state: State<'_, AppState>) -> AppInfoDto {
    AppInfoDto {
        version: APP_VERSION.to_string(),
        config_dir: state.paths.config_dir.display().to_string(),
        data_dir: state.paths.data_dir.display().to_string(),
        prices_file: state.paths.prices_file.display().to_string(),
        credentials_file: state.paths.credentials_file.display().to_string(),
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
    let today = ZonedDateTime::now().date();
    state
        .prices
        .selectable_models(provider, today)
        .into_iter()
        .map(|spec| ModelItemDto {
            custom: state.prices.is_custom(provider, &spec.name),
            name: spec.name,
            best: spec.best,
            efforts: spec.efforts,
            default_effort: spec.default_effort,
        })
        .collect()
}

#[tauri::command]
fn model_pricing(
    provider: Provider,
    model: String,
    state: State<'_, AppState>,
) -> Option<ModelPricingOverview> {
    let today = ZonedDateTime::now().date();
    model_pricing_overview(&state.prices, provider, &model, today)
}

#[tauri::command]
fn validate_files(
    provider: Provider,
    filenames: Vec<String>,
    code_execution: Option<bool>,
) -> Vec<String> {
    validate_files_for_provider_with_options(provider, &filenames, code_execution.unwrap_or(false))
}

pub(crate) fn job_to_dto(prices: &PriceBook, job: JobEntry) -> JobEntryDto {
    let costs = job_cost_breakdown(prices, &job);
    let stem = file_stem(&job.label);
    let provider = job.provider;
    let mode = job.mode;
    let rows = job
        .rows
        .into_iter()
        .map(|row| row_to_dto(row, provider, mode))
        .collect();
    JobEntryDto {
        name: job.name,
        provider,
        mode,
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
        estimated_total_usd: costs.estimated_total_usd,
        rows_usd: costs.rows_usd,
        comparison_label: costs.comparison_label,
        comparison_usd: costs.comparison_usd,
        rows,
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
    runner: State<'_, Arc<JobRunner>>,
) -> Result<(), String> {
    state
        .secrets
        .set_api_key(provider, &value)
        .map_err(|err| err.to_string())?;
    runner.invalidate_provider(provider);
    Ok(())
}

#[tauri::command]
fn delete_api_key(
    provider: Provider,
    state: State<'_, AppState>,
    runner: State<'_, Arc<JobRunner>>,
) -> Result<(), String> {
    state
        .secrets
        .delete_api_key(provider)
        .map_err(|err| err.to_string())?;
    runner.invalidate_provider(provider);
    Ok(())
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

#[tauri::command]
fn focus_main_window<R: tauri::Runtime>(app: tauri::AppHandle<R>) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Registriert alle IPC-Commands des Desktop-Hosts (gemeinsam für App-Start und `tauri::test`).
pub fn register_commands<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        app_info,
        focus_main_window,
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
        read_artifact_preview,
        open_artifact,
        save_artifact_as,
        retry_artifact_download,
        export_job_markdown,
        send_live_chat_message,
        retry_live_chat_turn,
        cancel_live_chat,
        prepare_live_chat_from_row,
        get_job,
        drive_status,
        drive_install_credentials,
        drive_install_credentials_json,
        drive_install_credentials_pair,
        drive_remove_credentials,
        drive_discover_credentials,
        drive_open_setup_page,
        drive_connect,
        drive_disconnect,
        drive_list_files,
        drive_import_files,
    ])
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
    let drive_config = DriveConfig::from_paths(&paths);

    let app_state = AppState {
        paths,
        store: Arc::clone(&store),
        secrets: Arc::new(SystemSecretStore),
        prices,
        opener: Arc::new(XdgSystemOpener),
    };

    register_commands(
        tauri::Builder::default()
            .plugin(tauri_plugin_dialog::init())
            .plugin(tauri_plugin_notification::init())
            .manage(app_state)
            .setup(move |app| {
                let cache: Arc<dyn aibui_core::FileCacheStore> =
                    Arc::new(SharedJobStoreCache::new(Arc::clone(&store)));
                let factory = Arc::new(DefaultProviderFactory::new(
                    SystemSecretStore,
                    Arc::clone(&cache),
                    data_dir.clone(),
                ));
                let live_factory = Arc::new(DefaultLiveChatProviderFactory::new(
                    SystemSecretStore,
                    cache,
                    data_dir.clone(),
                ));
                let sink = Arc::new(TauriEventSink::new(app.handle().clone()));
                let chat_sink = Arc::new(TauriLiveChatEventSink::new(app.handle().clone()));
                let runner = Arc::new(JobRunner::new(
                    Arc::clone(&store),
                    factory,
                    Arc::clone(&sink) as Arc<dyn aibui_core::JobEventSink>,
                    ArtifactStore::new(data_dir.clone()),
                ));
                let live_runner = Arc::new(LiveChatRunner::new(
                    Arc::clone(&store),
                    live_factory,
                    sink,
                    chat_sink,
                    ArtifactStore::new(data_dir),
                ));
                let drive_service = Arc::new(
                    DriveService::new(
                        drive_config,
                        Arc::new(SystemSecretStore),
                        Arc::new(XdgBrowserOpener),
                    )
                    .expect("Google-Drive-HTTP-Client konnte nicht initialisiert werden"),
                );
                let drive_backend: Arc<dyn DriveBackend> =
                    Arc::new(DefaultDriveBackend::new(drive_service));
                if let Err(err) = runner.recover_interrupted() {
                    tracing::warn!(error = %err, "Unterbrochene Starts konnten nicht bereinigt werden");
                }
                if let Err(err) = live_runner.recover_interrupted() {
                    tracing::warn!(error = %err, "Unterbrochene Live-Chats konnten nicht bereinigt werden");
                }
                app.manage(Arc::clone(&runner));
                app.manage(live_runner);
                app.manage(drive_backend);
                tauri::async_runtime::spawn(runner.run_polling_loop(POLL_INTERVAL));
                Ok(())
            }),
    )
    .run(tauri::generate_context!())
    .expect("Fehler beim Starten von AI Batch Rusty UI");
}

#[cfg(test)]
mod tests {
    use super::*;
    use aibui_core::JobStatus;

    fn make_row(
        key: &str,
        text: &str,
        finish: &str,
        input: u64,
        output: u64,
        error: Option<serde_json::Value>,
        secs: Option<u64>,
    ) -> JobRow {
        JobRow {
            key: key.to_string(),
            prompt: format!("Prompt für {key}"),
            text: text.to_string(),
            thinking: None,
            model: "gemini-4-carbon".to_string(),
            finish: finish.to_string(),
            usage: TokenUsage {
                input,
                cached: 0,
                thinking: 0,
                output,
                tool: 0,
                raw: serde_json::Value::Null,
            },
            error,
            secs,
            files: Vec::new(),
            replay_steps: Vec::new(),
        }
    }

    fn make_job(
        provider: Provider,
        mode: ExecutionMode,
        model: &str,
        rows: Vec<JobRow>,
    ) -> JobEntry {
        JobEntry {
            name: "batches/test-23".to_string(),
            provider,
            mode,
            label: "Testlauf".to_string(),
            model: model.to_string(),
            files: vec!["bericht.pdf".to_string()],
            file_paths: Vec::new(),
            prompts: BTreeMap::from([
                ("prompt-1".to_string(), "Erste Frage".to_string()),
                ("prompt-2".to_string(), "Zweite Frage".to_string()),
                ("prompt-3".to_string(), "Dritte Frage".to_string()),
            ]),
            system: String::new(),
            think: "high".to_string(),
            max_out: 32_768,
            cache: None,
            code: Some(true),
            interactions: None,
            description: None,
            created: "2026-12-19T19:30:00".to_string(),
            status: JobStatus::Succeeded,
            provider_state: Some("JOB_STATE_SUCCEEDED".to_string()),
            api_model: None,
            container_id: None,
            error: None,
            rows,
        }
    }

    fn sample_batch_dto() -> JobEntryDto {
        let prices = PriceBook::built_in();
        let rows = vec![
            make_row(
                "prompt-1",
                "Antwort",
                "STOP",
                1_000_000,
                1_000_000,
                None,
                Some(12),
            ),
            make_row("prompt-2", "Teilantwort", "MAX_TOKENS", 10, 1, None, None),
            make_row(
                "prompt-3",
                "",
                "FAILED",
                0,
                0,
                Some(serde_json::json!({ "message": "Interaktion 404" })),
                None,
            ),
        ];
        job_to_dto(
            &prices,
            make_job(
                Provider::Gemini,
                ExecutionMode::Batch,
                "gemini-4-carbon",
                rows,
            ),
        )
    }

    #[test]
    fn job_to_dto_computes_batch_cost_breakdown_and_preserves_small_amounts() {
        let dto = sample_batch_dto();
        assert_eq!(dto.estimated_total_usd.as_deref(), Some("12.000030"));
        assert_eq!(
            dto.comparison_label.as_deref(),
            Some("Im Hintergrund-Modus")
        );
        assert_eq!(dto.comparison_usd.as_deref(), Some("24.00006"));
        assert_eq!(dto.rows_usd.len(), 2);
        assert_eq!(
            dto.rows_usd.get("prompt-1").map(String::as_str),
            Some("12.0")
        );
        assert_eq!(
            dto.rows_usd.get("prompt-2").map(String::as_str),
            Some("0.000030")
        );
        assert!(!dto.rows_usd.contains_key("prompt-3"));
    }

    #[test]
    fn job_to_dto_maps_row_errors_finish_notices_and_secs() {
        let dto = sample_batch_dto();
        assert!(dto.rows[0].finish_notice.is_none());
        assert_eq!(dto.rows[0].secs, Some(12));

        let max_tokens = dto.rows[1]
            .finish_notice
            .as_ref()
            .expect("MAX_TOKENS-Warnung erwartet");
        assert!(max_tokens.warning.contains("Abgeschnitten"));
        let hint = max_tokens
            .hint
            .as_deref()
            .expect("Hintergrund-Hinweis erwartet");
        assert!(hint.contains("Hintergrund"));
        assert!(hint.contains("32.768"));

        assert_eq!(
            dto.rows[2].error,
            Some(serde_json::json!({ "message": "Interaktion 404" }))
        );
        let failed = dto.rows[2]
            .finish_notice
            .as_ref()
            .expect("FAILED-Warnung erwartet");
        assert!(failed.warning.contains("FAILED"));
        assert!(failed.hint.is_none());
    }

    #[test]
    fn job_to_dto_background_compares_to_batch_and_omits_background_hint() {
        let prices = PriceBook::built_in();
        let rows = vec![make_row(
            "prompt-1",
            "Teilantwort",
            "MAX_TOKENS",
            1_000_000,
            1_000_000,
            None,
            None,
        )];
        let dto = job_to_dto(
            &prices,
            make_job(
                Provider::Gemini,
                ExecutionMode::Background,
                "gemini-4-carbon",
                rows,
            ),
        );

        assert_eq!(dto.estimated_total_usd.as_deref(), Some("24"));
        assert_eq!(dto.comparison_label.as_deref(), Some("Als Batch"));
        assert_eq!(dto.comparison_usd.as_deref(), Some("12.0"));
        let notice = dto.rows[0]
            .finish_notice
            .as_ref()
            .expect("MAX_TOKENS-Warnung erwartet");
        assert!(notice.hint.is_none());
    }

    #[test]
    fn job_to_dto_omits_costs_for_empty_rows_unknown_model_and_non_background_comparison() {
        let prices = PriceBook::built_in();

        let empty_dto = job_to_dto(
            &prices,
            make_job(
                Provider::Gemini,
                ExecutionMode::Batch,
                "gemini-4-carbon",
                Vec::new(),
            ),
        );
        assert!(empty_dto.estimated_total_usd.is_none());
        assert!(empty_dto.rows_usd.is_empty());
        assert!(empty_dto.comparison_label.is_none());
        assert!(empty_dto.comparison_usd.is_none());

        let mut unknown_row = make_row("prompt-1", "Text", "STOP", 100, 50, None, None);
        unknown_row.model = "unbekanntes-testmodell".to_string();
        let unknown_dto = job_to_dto(
            &prices,
            make_job(
                Provider::Gemini,
                ExecutionMode::Batch,
                "unbekanntes-testmodell",
                vec![unknown_row],
            ),
        );
        assert!(unknown_dto.estimated_total_usd.is_none());
        assert!(unknown_dto.rows_usd.is_empty());
        assert!(unknown_dto.comparison_label.is_none());
        assert!(unknown_dto.comparison_usd.is_none());

        let openai_dto = job_to_dto(
            &prices,
            make_job(
                Provider::OpenAi,
                ExecutionMode::Batch,
                "gpt-6.3-astra",
                vec![make_row(
                    "prompt-1", "Text", "STOP", 100_000, 50_000, None, None,
                )],
            ),
        );
        assert!(openai_dto.estimated_total_usd.is_some());
        assert_eq!(openai_dto.rows_usd.len(), 1);
        assert!(openai_dto.comparison_label.is_none());
        assert!(openai_dto.comparison_usd.is_none());
    }

    #[test]
    fn job_to_dto_preserves_request_details_and_raw_usage_variants() {
        let prices = PriceBook::built_in();
        let raw_claude = serde_json::json!({
            "cache_creation": {
                "ephemeral_5m_input_tokens": 12,
                "ephemeral_1h_input_tokens": 64
            },
            "service_tier": "batch"
        });
        let mut r1 = make_row("prompt-1", "Antwort 1", "STOP", 100, 20, None, None);
        r1.usage.raw = raw_claude.clone();
        let mut r2 = make_row("prompt-2", "Antwort 2", "STOP", 50, 10, None, None);
        r2.usage.raw = serde_json::json!({});
        let r3 = make_row("prompt-10", "Antwort 10", "STOP", 10, 5, None, None);

        let mut job = make_job(
            Provider::Claude,
            ExecutionMode::Batch,
            "claude-sonnet-5-5",
            vec![r1, r2, r3],
        );
        job.system = "Antworte strikt im Markdown-Format.".to_string();
        job.files = vec!["b.pdf".to_string(), "a.csv".to_string()];
        job.prompts = BTreeMap::from([
            ("prompt-10".to_string(), "Zehnte Frage".to_string()),
            ("prompt-2".to_string(), "Zweite Frage".to_string()),
            ("prompt-1".to_string(), "Erste Frage".to_string()),
        ]);

        let dto = job_to_dto(&prices, job);
        assert_eq!(dto.system, "Antworte strikt im Markdown-Format.");
        assert_eq!(dto.files, vec!["b.pdf", "a.csv"]);
        assert_eq!(dto.prompts.len(), 3);
        assert_eq!(dto.rows[0].usage.raw, raw_claude);
        assert_eq!(dto.rows[1].usage.raw, serde_json::json!({}));
        assert_eq!(dto.rows[2].usage.raw, serde_json::Value::Null);
    }
}
