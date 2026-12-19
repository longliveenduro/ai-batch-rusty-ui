//! GUI-freie Fachlogik für **AI Batch Rusty UI**.
//!
//! Dieser Crate kapselt Domänentypen, Provider-Schnittstellen, Modelltabelle,
//! `prices.toml`-Parsing, Kostenschätzung, SQLite-Persistenz, Legacy-Import aus
//! `ai-batch-ui` (`batch_jobs.json`) und die Schlüsselbund-Anbindung.
//!
//! Alle Module sind vollständig offline testbar (ohne Internet, API-Keys oder
//! GTK-/WebKit-Abhängigkeiten).

pub mod error;
pub mod file_cache;
pub mod http;
pub mod legacy_import;
pub mod logging;
pub mod models;
pub mod pricefile;
pub mod pricing;
pub mod provider;
pub mod records;
pub mod secrets;
pub mod storage;

pub use error::CoreError;
pub use file_cache::{
    CLAUDE_FILE_MIN_REMAINING, CLAUDE_FILE_TTL, CachedFile, FileCacheStore, FileUploadRequest,
    GEMINI_FILE_TTL, OPENAI_FILE_TTL, SharedJobStoreCache, UploadReceipt, get_or_upload_file,
    get_or_upload_file_simple, sha256_hex,
};
pub use http::{
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_IPV4_FIRST_HOSTS, DEFAULT_OVERALL_TIMEOUT,
    DEFAULT_READ_TIMEOUT, DnsLookup, HttpClientConfig, Ipv4FirstResolver, QUICK_CALL_TIMEOUT,
    QUICK_CONNECT_TIMEOUT, SystemDnsLookup, build_http_client, format_reqwest_error,
    is_connect_timeout_error, is_ipv4_first_host, is_timeout_error, order_ipv4_first,
};
pub use legacy_import::{parse_legacy_batch_jobs, read_legacy_batch_jobs};
pub use logging::{
    DEFAULT_LOG_FILTER, LOG_BACKUPS, LOG_FILE_NAME, LOG_MAX_BYTES, LoggingInitReport,
    build_masked_subscriber, init_logging, mask_secrets, size_text,
};
pub use models::{
    EFFORTS_AS_OF, MAX_MODELS_PER_PROVIDER, ModelSpec, PRICES_AS_OF, PricePeriod, PriceTier,
    best_model, built_in_models, find_model_in, selectable_models,
};
pub use pricefile::{PriceFileResult, parse_price_toml, read_price_file};
pub use pricing::{
    BATCH_FACTOR, ModelPricingOverview, PeriodPricingOverview, PriceBook, PricingRow,
    RunCostEstimate, active_period, estimate_row_cost, estimate_run_cost, model_pricing_overview,
    tier_for_prompt,
};
pub use provider::{
    BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest, ExecutionMode, FileKind,
    LiveChatProvider, LiveChatRequest, LiveChatStreamEvent, Provider, ProviderSpec, UploadedFile,
    classify_file, provider_spec, provider_specs, validate_files_for_provider,
};
pub use records::{JobEntry, JobRow, JobStatus, RowFile, TokenUsage};
pub use secrets::{InMemorySecretStore, KeySource, KeyStatus, SecretStore, SystemSecretStore};
pub use storage::{AppPaths, ImportReport, JobStore};
