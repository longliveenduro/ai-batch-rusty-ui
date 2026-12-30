//! GUI-freie Fachlogik für **AI Batch Rusty UI**.
//!
//! Dieser Crate kapselt Domänentypen, Provider-Schnittstellen, Modelltabelle,
//! `prices.toml`-Parsing, Kostenschätzung, SQLite-Persistenz, Legacy-Import aus
//! `ai-batch-ui` (`batch_jobs.json`) und die Schlüsselbund-Anbindung.
//!
//! Alle Module sind vollständig offline testbar (ohne Internet, API-Keys oder
//! GTK-/WebKit-Abhängigkeiten).

pub mod artifacts;
pub mod drive;
pub mod error;
pub mod export;
pub mod file_cache;
pub mod gemini;
pub mod http;
pub mod jobs;
pub mod legacy_import;
pub mod live_chat;
pub mod logging;
pub mod models;
pub mod naming;
pub mod pricefile;
pub mod pricing;
pub mod provider;
pub mod records;
pub mod secrets;
pub mod storage;
pub mod talk;
pub mod version;

pub use artifacts::{
    ArtifactKind, ArtifactStore, MAX_ARTIFACT_PATH_PART, MAX_PREVIEW_BYTES, artifact_extension,
    artifact_kind, artifact_mime_type, safe_part, write_file_atomic,
};
pub use drive::api::{
    DEFAULT_DRIVE_API_BASE_URL, DRIVE_LIST_PAGE_SIZE, DriveFileItem, DriveItemKind,
    MAX_DRIVE_DOWNLOAD_BYTES, MIME_GOOGLE_DOC, MIME_GOOGLE_DRAWING, MIME_GOOGLE_SHEETS,
    MIME_GOOGLE_SLIDES, MIME_PDF, build_list_query, classify_drive_mime, ensure_pdf_extension,
    is_exportable_google_mime, parse_drive_id,
};
pub use drive::credentials::{
    CREDENTIALS_SETUP_HINT, DEFAULT_GOOGLE_AUTH_URI, DEFAULT_GOOGLE_TOKEN_URI,
    DRIVE_READONLY_SCOPE, DriveClientCredentials, DriveCredentialsSource, StoredDriveToken,
    build_credentials_json, build_embedded_credentials, embedded_app_credentials,
    install_credentials_bytes, install_credentials_json_text, install_credentials_pair,
    load_credentials_file, masked_client_id, missing_credentials_message, parse_credentials_json,
    remove_credentials_file,
};
pub use drive::discovery::{
    DiscoveryRoot, DriveCredentialCandidate, MAX_CREDENTIAL_FILE_BYTES, MAX_DISCOVERED_CANDIDATES,
    default_discovery_roots, discover_credential_candidates,
};
pub use drive::oauth::{
    PkcePair, await_loopback_callback, build_authorization_url, encode_form_body,
    exchange_authorization_code, generate_state, parse_query_params, percent_decode,
    percent_encode, s256_challenge,
};
pub use drive::{
    BrowserOpener, DEFAULT_OAUTH_TIMEOUT, DriveConfig, DriveImportBatchResult, DriveImportResult,
    DriveService, DriveSetupPage, DriveStatus, XdgBrowserOpener,
};
pub use error::CoreError;
pub use export::{export_filename, job_markdown};
pub use file_cache::{
    CLAUDE_FILE_MIN_REMAINING, CLAUDE_FILE_TTL, CachedFile, FileCacheStore, FileUploadRequest,
    GEMINI_FILE_TTL, OPENAI_FILE_TTL, SharedJobStoreCache, UploadReceipt, get_or_upload_file,
    get_or_upload_file_simple, sha256_hex,
};
pub use gemini::transport::{
    DEFAULT_GEMINI_BASE_URL, GeminiApiError, GeminiBatchJobInfo, GeminiFileInfo,
    GeminiHttpTransport, GeminiTransport, UPLOAD_CHUNK_SIZE,
};
pub use gemini::{
    GEMINI_FILE_POLL_INTERVAL, GEMINI_FILE_PROCESSING_TIMEOUT, GEMINI_RETRY_BASE_DELAY,
    GeminiConfig, GeminiProvider,
};
pub use http::{
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_IPV4_FIRST_HOSTS, DEFAULT_OVERALL_TIMEOUT,
    DEFAULT_READ_TIMEOUT, DnsLookup, HttpClientConfig, Ipv4FirstResolver, QUICK_CALL_TIMEOUT,
    QUICK_CONNECT_TIMEOUT, STREAMING_OVERALL_TIMEOUT, SystemDnsLookup, build_http_client,
    format_reqwest_error, is_connect_timeout_error, is_ipv4_first_host, is_timeout_error,
    order_ipv4_first,
};
pub use jobs::{
    DefaultProviderFactory, JobEvent, JobEventSink, JobNamer, JobRunner, MAX_POLL_ERRORS,
    MIN_OUTPUT_TOKENS, NoopEventSink, POLL_INTERVAL, PollAction, PollOutcome, PreparedStart,
    ProviderFactory, ReusedInputs, StartJobRequest, StartedJob, continue_conversation,
    is_fatal_poll_error, missing_key_message, placeholder_entry, poll_outcome, prepare_start,
    reuse_inputs, unready_provider_message,
};
pub use legacy_import::{parse_legacy_batch_jobs, read_legacy_batch_jobs};
pub use live_chat::claude::ClaudeLiveChatProvider;
pub use live_chat::gemini::GeminiLiveChatProvider;
pub use live_chat::openai::OpenAiLiveChatProvider;
pub use live_chat::{
    ANTHROPIC_API_VERSION, CLAUDE_CACHE_TTL, CLAUDE_CODE_EXECUTION_TOOL_TYPE,
    CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS, ClaudeLiveChatConfig, DEFAULT_CLAUDE_BASE_URL,
    DEFAULT_OPENAI_BASE_URL, DefaultLiveChatProviderFactory, LiveChatEvent, LiveChatEventSink,
    LiveChatProviderFactory, LiveChatRunner, LiveChatSeed, LiveChatSeedTurn, LiveChatTurnTask,
    NoopLiveChatEventSink, OpenAiLiveChatConfig, RetryLiveChatRequest, SendLiveChatRequest,
    SseEvent, SseParser, StartedLiveChatTurn, consume_sse_response, live_chat_seed_from_job,
};
pub use logging::{
    DEFAULT_LOG_FILTER, LOG_BACKUPS, LOG_FILE_NAME, LOG_MAX_BYTES, LoggingInitReport,
    build_masked_subscriber, init_logging, mask_secrets, size_text,
};
pub use models::{
    EFFORTS_AS_OF, MAX_MODELS_PER_PROVIDER, ModelSpec, PRICES_AS_OF, PricePeriod, PriceTier,
    best_model, built_in_models, find_model_in, is_gemini_4_family, selectable_models,
};
pub use naming::{
    AutoNameConfig, DEFAULT_NAME_MODEL, DEFAULT_NAME_THINK, LabelChoice, NAME_INSTRUCTION,
    NAME_MAX_CHARS, NAME_MAX_OUTPUT_TOKENS, NAME_SOURCE_CHARS, NAME_SOURCE_PROMPTS,
    NAME_THINK_LEVELS, choose_label, clean_name, default_label, file_stem, label_kind,
    naming_source, normalize_description_input, normalize_label_input, parse_conversation,
    resolve_auto_name_config,
};
pub use pricefile::{PriceFileResult, parse_price_toml, read_price_file};
pub use pricing::{
    BATCH_FACTOR, GEMINI_IMPLICIT_CACHE_MIN_TOKENS, GEMINI_PAID_CACHE_WRITES_SINCE,
    ModelPricingOverview, PeriodPricingOverview, PriceBook, PricingRow, RunCostEstimate,
    active_period, estimate_row_cost, estimate_run_cost, model_pricing_overview, tier_for_prompt,
};
pub use provider::{
    BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest,
    CLAUDE_CODE_EXECUTION_OFFICE_EXTENSIONS, CLAUDE_CONTAINER_UPLOAD_EXTENSIONS,
    CLAUDE_OFFICE_EXTENSIONS, ExecutionMode, FileKind, LiveChatMessage, LiveChatProvider,
    LiveChatRequest, LiveChatRole, LiveChatStreamEvent, Provider, ProviderSpec, UploadedFile,
    classify_file, is_claude_code_execution_only_file, is_claude_container_upload_file, mime_kind,
    provider_spec, provider_specs, validate_files_for_provider,
    validate_files_for_provider_with_options,
};
pub use records::{
    FinishNotice, JobEntry, JobRow, JobStatus, RowFile, TokenUsage, finish_notice, keyed_prompts,
    ordered_prompts, prompt_key, prompt_key_number, sort_rows,
};
pub use secrets::{
    DRIVE_OAUTH_KEYRING_ACCOUNT, InMemorySecretStore, KeySource, KeyStatus, SecretStore,
    SystemSecretStore,
};
pub use storage::{AppPaths, ImportReport, JobStore, job_matches_query};
pub use talk::{
    TALK_BEGIN, TALK_END, TALK_INTRO, TALK_NEW, conversation_text, history_turns, split_prompts,
    talk_mine, talk_safe, talk_yours, unfinished_conversations,
};
pub use version::APP_VERSION;
