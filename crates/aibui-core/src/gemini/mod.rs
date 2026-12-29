//! Google-Gemini-Implementierung von [`BatchProvider`] (Batch & Hintergrund/Long Decode).
//!
//! Bündelt Files-API-Upload mit SHA-256-Cache und `ACTIVE`-Polling, Batch API
//! (`generateContent`), Hintergrund-Modus (Interactions API), Code-Execution-Bilder
//! unter `<data_dir>/artifacts/` sowie schnelles Auto-Naming.

pub mod background;
pub mod batch;
pub mod images;
pub mod parser;
pub mod transport;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use serde_json::{Value, json};

use crate::CoreError;
use crate::artifacts::ArtifactStore;
use crate::file_cache::{
    CachedFile, FileCacheStore, FileUploadRequest, GEMINI_FILE_TTL, UploadReceipt,
    get_or_upload_file,
};
use crate::gemini::background::{
    cancel_gemini_background, poll_gemini_background, start_gemini_background,
};
use crate::gemini::batch::{cancel_gemini_batch, poll_gemini_batch, start_gemini_batch};
use crate::gemini::parser::extract_generate_content_text;
use crate::gemini::transport::{
    DEFAULT_GEMINI_BASE_URL, GeminiFileInfo, GeminiHttpTransport, GeminiTransport, file_uri_for,
};
use crate::http::HttpClientConfig;
use crate::jobs::factory::JobNamer;
use crate::models::is_gemini_4_family;
use crate::naming::{
    AutoNameConfig, LabelChoice, NAME_INSTRUCTION, NAME_MAX_OUTPUT_TOKENS, choose_label,
    clean_name, naming_source,
};
use crate::provider::{
    BatchJobHandle, BatchPollResult, BatchProvider, BatchStartRequest, ExecutionMode, Provider,
    UploadedFile, classify_file,
};

/// Abfrageabstand beim Warten, bis Google eine Datei fertig verarbeitet hat.
pub const GEMINI_FILE_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Maximale Wartezeit auf den Status `ACTIVE` einer hochgeladenen Datei.
pub const GEMINI_FILE_PROCESSING_TIMEOUT: Duration = Duration::from_secs(600);

/// Basis-Wartezeit zwischen zwei 429-Wiederholungsversuchen beim Hintergrund-Start.
pub const GEMINI_RETRY_BASE_DELAY: Duration = Duration::from_secs(10);

const PROGRESS_LOG_INTERVAL: Duration = Duration::from_secs(30);

/// Laufzeitkonfiguration für [`GeminiProvider`].
#[derive(Debug, Clone)]
pub struct GeminiConfig {
    pub base_url: String,
    pub http: HttpClientConfig,
    pub quick_http: HttpClientConfig,
    pub file_poll_interval: Duration,
    pub file_processing_timeout: Duration,
    pub retry_base_delay: Duration,
}

impl Default for GeminiConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_GEMINI_BASE_URL.to_string(),
            http: HttpClientConfig::default(),
            quick_http: HttpClientConfig::quick(),
            file_poll_interval: GEMINI_FILE_POLL_INTERVAL,
            file_processing_timeout: GEMINI_FILE_PROCESSING_TIMEOUT,
            retry_base_delay: GEMINI_RETRY_BASE_DELAY,
        }
    }
}

/// Erzeugt den `cache_control`-Eintrag zum Deaktivieren von Cache-Schreibvorgängen
/// auf Gemini-4-Modellen (ohne Auswirkung auf ältere Modelle oder aktives Caching).
pub(crate) fn cache_control_off_entry(
    enable_prompt_cache: bool,
    model: &str,
    off_value: &str,
) -> Option<(String, Value)> {
    (!enable_prompt_cache && is_gemini_4_family(model))
        .then(|| ("cache_control".to_string(), json!({ "mode": off_value })))
}

/// Konkreter `BatchProvider` für Google Gemini (Batch & Hintergrund / Long Decode).
pub struct GeminiProvider {
    transport: Arc<dyn GeminiTransport>,
    cache: Arc<dyn FileCacheStore>,
    artifacts: ArtifactStore,
    config: GeminiConfig,
}

async fn verify_remote_file(
    transport: &dyn GeminiTransport,
    remote_file_id: &str,
    original_name: &str,
) -> bool {
    match transport.get_file(remote_file_id).await {
        Ok(info) if info.is_active() => true,
        Ok(info) => {
            tracing::info!(
                file = original_name,
                state = info.state.as_deref().unwrap_or("unbekannt"),
                "Gemini: Gemerkte Datei ist nicht ACTIVE – erneuter Upload"
            );
            false
        }
        Err(err) => {
            tracing::info!(
                file = original_name,
                error = %err,
                "Gemini: Gemerkte Datei nicht abrufbar – erneuter Upload"
            );
            false
        }
    }
}

impl GeminiProvider {
    /// Erstellt einen produktiven Provider mit Standardkonfiguration.
    pub fn new(
        api_key: impl Into<String>,
        cache: Arc<dyn FileCacheStore>,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, CoreError> {
        Self::with_config(api_key, GeminiConfig::default(), cache, data_dir)
    }

    /// Erstellt einen produktiven Provider mit angepasster HTTP-/Timeout-Konfiguration.
    pub fn with_config(
        api_key: impl Into<String>,
        config: GeminiConfig,
        cache: Arc<dyn FileCacheStore>,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, CoreError> {
        let transport =
            GeminiHttpTransport::new(api_key, &config.base_url, &config.http, &config.quick_http)?;
        Ok(Self::with_transport(
            Arc::new(transport),
            config,
            cache,
            data_dir,
        ))
    }

    /// Erstellt einen Provider mit austauschbarem Transport (für Offline-Tests).
    pub fn with_transport(
        transport: Arc<dyn GeminiTransport>,
        config: GeminiConfig,
        cache: Arc<dyn FileCacheStore>,
        data_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            transport,
            cache,
            artifacts: ArtifactStore::new(data_dir),
            config,
        }
    }

    /// Zugriff auf die lokale Artefakt-Ablage (`<data_dir>/artifacts/`).
    pub fn artifacts(&self) -> &ArtifactStore {
        &self.artifacts
    }

    /// Erzeugt einen kurzen Verlaufstitel aus den ersten Prompts (kein Batch-Aufruf).
    pub async fn generate_job_name(
        &self,
        prompts: &[String],
        name_config: &AutoNameConfig,
    ) -> Result<String, CoreError> {
        let source = naming_source(prompts);
        if source.is_empty() {
            return Ok(String::new());
        }
        let body = json!({
            "system_instruction": { "parts": [{ "text": NAME_INSTRUCTION }] },
            "contents": [{ "role": "user", "parts": [{ "text": source }] }],
            "generation_config": {
                "max_output_tokens": NAME_MAX_OUTPUT_TOKENS,
                "thinking_config": { "thinking_level": name_config.thinking_level },
            },
        });
        let response = self
            .transport
            .generate_content_quick(&name_config.model, body)
            .await?;
        Ok(clean_name(&extract_generate_content_text(&response)))
    }

    /// Bestimmt den Namen eines neuen Jobs (eingetippt, auto-generiert oder Standardname).
    pub async fn choose_job_label(
        &self,
        typed: &str,
        provider: Provider,
        mode: ExecutionMode,
        prompts: &[String],
        auto_enabled: bool,
        name_config: &AutoNameConfig,
    ) -> LabelChoice {
        let generator = || self.generate_job_name(prompts, name_config);
        choose_label(
            typed,
            provider,
            mode,
            &ZonedDateTime::now(),
            auto_enabled,
            Some(generator),
        )
        .await
    }

    async fn wait_until_active(
        &self,
        filename: &str,
        mut info: GeminiFileInfo,
    ) -> Result<GeminiFileInfo, CoreError> {
        let started = Instant::now();
        let mut next_report = PROGRESS_LOG_INTERVAL;
        while info.is_processing() {
            let elapsed = started.elapsed();
            if elapsed >= self.config.file_processing_timeout {
                let secs = self.config.file_processing_timeout.as_secs();
                tracing::error!(
                    file = filename,
                    name = %info.name,
                    elapsed_secs = elapsed.as_secs(),
                    "Gemini: Datei steht nach Timeout weiter auf PROCESSING"
                );
                return Err(CoreError::Provider {
                    provider: "Gemini".to_string(),
                    message: format!(
                        "Gemini hat „{filename}“ nach {secs} Sekunden noch nicht fertig verarbeitet (Status PROCESSING)."
                    ),
                });
            }
            if elapsed >= next_report {
                tracing::info!(
                    file = filename,
                    elapsed_secs = elapsed.as_secs(),
                    "Gemini: Datei wird noch verarbeitet (Status PROCESSING)"
                );
                next_report += PROGRESS_LOG_INTERVAL;
            }
            if !self.config.file_poll_interval.is_zero() {
                tokio::time::sleep(self.config.file_poll_interval).await;
            }
            info = self.transport.get_file(&info.name).await?;
        }
        if !info.is_active() {
            let state = info.state.as_deref().unwrap_or("unbekannt");
            return Err(CoreError::Provider {
                provider: "Gemini".to_string(),
                message: format!("Gemini konnte „{filename}“ nicht verarbeiten (Status {state})."),
            });
        }
        Ok(info)
    }
}

fn validate_start_request(request: &BatchStartRequest) -> Result<(), CoreError> {
    if request.model.trim().is_empty() {
        return Err(CoreError::Validation(
            "Modellname darf nicht leer sein.".to_string(),
        ));
    }
    if request.prompts.is_empty() {
        return Err(CoreError::Validation(
            "Es fehlt noch mindestens ein Prompt.".to_string(),
        ));
    }
    if request.max_output_tokens == 0 {
        return Err(CoreError::Validation(
            "max_output_tokens muss größer als 0 sein.".to_string(),
        ));
    }
    Ok(())
}

/// Kleiner Adapter von `Arc<dyn FileCacheStore>` auf `FileCacheStore` für `get_or_upload_file`.
pub(crate) struct SharedCacheRef(pub(crate) Arc<dyn FileCacheStore>);

impl FileCacheStore for SharedCacheRef {
    fn get_cached_file(
        &self,
        provider: Provider,
        sha256: &str,
    ) -> Result<Option<CachedFile>, CoreError> {
        self.0.get_cached_file(provider, sha256)
    }

    fn put_cached_file(&self, entry: &CachedFile) -> Result<(), CoreError> {
        self.0.put_cached_file(entry)
    }

    fn delete_cached_file(&self, provider: Provider, sha256: &str) -> Result<bool, CoreError> {
        self.0.delete_cached_file(provider, sha256)
    }

    fn prune_expired_files(&self, now: Timestamp) -> Result<usize, CoreError> {
        self.0.prune_expired_files(now)
    }
}

#[async_trait]
impl BatchProvider for GeminiProvider {
    fn provider(&self) -> Provider {
        Provider::Gemini
    }

    async fn upload_file(
        &self,
        filename: &str,
        bytes: &[u8],
        _mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        let (_kind, canonical_mime) = classify_file(filename)?;
        let cache = SharedCacheRef(Arc::clone(&self.cache));
        let now = Timestamp::now();
        let req = FileUploadRequest {
            provider: Provider::Gemini,
            original_name: filename,
            mime_type: canonical_mime,
            bytes,
            min_remaining_ttl: SignedDuration::ZERO,
        };
        get_or_upload_file(
            &cache,
            req,
            now,
            |cached| {
                let transport = Arc::clone(&self.transport);
                let remote_id = cached.remote_file_id.clone();
                let original_name = cached.original_name.clone();
                async move { verify_remote_file(transport.as_ref(), &remote_id, &original_name).await }
            },
            || async {
                let uploaded = self
                    .transport
                    .upload_file(filename, bytes, canonical_mime)
                    .await?;
                let active = self.wait_until_active(filename, uploaded).await?;
                let remote_file_id = active
                    .uri
                    .unwrap_or_else(|| file_uri_for(&self.config.base_url, &active.name));
                let expires_at = active.expiration_time.or(Some(now + GEMINI_FILE_TTL));
                Ok(UploadReceipt {
                    remote_file_id,
                    expires_at,
                })
            },
        )
        .await
    }

    async fn start_batch(&self, request: BatchStartRequest) -> Result<BatchJobHandle, CoreError> {
        validate_start_request(&request)?;
        match request.mode {
            ExecutionMode::Batch => {
                start_gemini_batch(self.transport.as_ref(), &self.config.base_url, &request).await
            }
            ExecutionMode::Background => {
                start_gemini_background(
                    self.transport.as_ref(),
                    &self.config.base_url,
                    self.config.retry_base_delay,
                    &request,
                )
                .await
            }
            ExecutionMode::LiveChat => Err(CoreError::Validation(
                "Live-Chat wird nicht über BatchProvider gestartet (geplant für M4).".to_string(),
            )),
        }
    }

    async fn poll_batch(&self, handle: &BatchJobHandle) -> Result<BatchPollResult, CoreError> {
        if handle.is_background() {
            poll_gemini_background(self.transport.as_ref(), &self.artifacts, handle).await
        } else {
            poll_gemini_batch(self.transport.as_ref(), &self.artifacts, handle).await
        }
    }

    async fn cancel_batch(&self, handle: &BatchJobHandle) -> Result<(), CoreError> {
        if handle.is_background() {
            cancel_gemini_background(self.transport.as_ref(), handle).await
        } else {
            cancel_gemini_batch(self.transport.as_ref(), handle).await
        }
    }
}

#[async_trait]
impl JobNamer for GeminiProvider {
    async fn choose_job_label(
        &self,
        typed: &str,
        provider: Provider,
        mode: ExecutionMode,
        prompts: &[String],
        auto_enabled: bool,
        config: &AutoNameConfig,
    ) -> LabelChoice {
        GeminiProvider::choose_job_label(self, typed, provider, mode, prompts, auto_enabled, config)
            .await
    }

    async fn generate_job_name(
        &self,
        prompts: &[String],
        config: &AutoNameConfig,
    ) -> Result<String, CoreError> {
        GeminiProvider::generate_job_name(self, prompts, config).await
    }
}
