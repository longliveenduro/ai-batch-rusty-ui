//! Anthropic-Claude-Implementierung von [`LiveChatProvider`] (`/v1/messages` SSE & `/v1/files`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};
use reqwest::Client;
use reqwest::header::{ACCEPT, HeaderValue};
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::CoreError;
use crate::artifacts::ArtifactStore;
use crate::file_cache::{
    CLAUDE_FILE_TTL, FileCacheStore, FileUploadRequest, UploadReceipt, get_or_upload_file,
};
use crate::gemini::SharedCacheRef;
use crate::http::{HttpClientConfig, build_http_client, format_reqwest_error};
use crate::live_chat::claude_stream::{
    ClaudeSegmentResult, ClaudeStreamAcc, ClaudeTurnTotals, is_expired_container_http_error,
};
use crate::live_chat::sse::consume_sse_response;
use crate::live_chat::{
    artifact_scope, custom_effort, elapsed_secs, emit_stream_failed, ensure_upload_ok,
    extract_api_error_message, last_user_prompt, make_provider_error, map_messages_with_files,
    non_empty_str, require_upload_id, sensitive_header, validate_live_request,
};
use crate::logging::mask_secrets;
use crate::provider::{
    FileKind, LiveChatMessage, LiveChatProvider, LiveChatRequest, LiveChatRole,
    LiveChatStreamEvent, Provider, UploadedFile, classify_file, is_claude_container_upload_file,
    mime_kind, validate_files_for_provider_with_options,
};
use crate::records::RowFile;

/// Standard-Basis-URL der Anthropic REST API.
pub const DEFAULT_CLAUDE_BASE_URL: &str = "https://api.anthropic.com";

/// API-Version für Anthropic `/v1/messages` und `/v1/files`.
pub const ANTHROPIC_API_VERSION: &str = "2023-06-01";

/// Lebensdauer der expliziten Prompt-Cache-Marke auf dem Datei-Prefix (GA, kein Beta-Header nötig).
pub const CLAUDE_CACHE_TTL: &str = "1h";

/// Werkzeugtyp für die serverseitige Claude-Code-Ausführung (GA, kein Beta-Header nötig;
/// identische Laufzeit und Wire-Format wie `code_execution_20260120` inkl. REPL-State-Persistenz
/// bei Container-Wiederverwendung & PTC, zusätzlich mit 90-s-Zellenhinweis).
pub const CLAUDE_CODE_EXECUTION_TOOL_TYPE: &str = "code_execution_20260521";

/// Maximale Anzahl automatischer Fortsetzungen bei `stop_reason: "pause_turn"` (5 Requests gesamt).
pub const CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS: usize = 4;

const CLAUDE_LIVE_MIN_REMAINING: SignedDuration = SignedDuration::from_mins(5);

enum ClaudeAttemptError {
    ExpiredContainer,
    Fatal(CoreError),
}

/// Konfiguration für [`ClaudeLiveChatProvider`] (auch wiederverwendbar in Issue #5).
#[derive(Debug, Clone)]
pub struct ClaudeLiveChatConfig {
    pub base_url: String,
    pub http: HttpClientConfig,
    pub streaming_http: HttpClientConfig,
}

impl Default for ClaudeLiveChatConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_CLAUDE_BASE_URL.to_string(),
            http: HttpClientConfig::default(),
            streaming_http: HttpClientConfig::streaming(),
        }
    }
}

/// Streaming-Chat-Client und Files-API-Uploader für Anthropic Claude (`/v1/messages`).
pub struct ClaudeLiveChatProvider {
    client: Client,
    streaming_client: Client,
    base_url: String,
    api_key: String,
    cache: Arc<dyn FileCacheStore>,
    artifacts: ArtifactStore,
}

impl ClaudeLiveChatProvider {
    pub fn new(
        api_key: impl Into<String>,
        cache: Arc<dyn FileCacheStore>,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, CoreError> {
        Self::with_config(api_key, ClaudeLiveChatConfig::default(), cache, data_dir)
    }

    pub fn with_config(
        api_key: impl Into<String>,
        config: ClaudeLiveChatConfig,
        cache: Arc<dyn FileCacheStore>,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, CoreError> {
        let client = build_http_client(&config.http)?;
        let streaming_client = build_http_client(&config.streaming_http)?;
        Ok(Self {
            client,
            streaming_client,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            cache,
            artifacts: ArtifactStore::new(data_dir),
        })
    }

    /// Zugriff auf die lokale Artefakt-Ablage (`<data_dir>/artifacts/`).
    pub fn artifacts(&self) -> &ArtifactStore {
        &self.artifacts
    }

    fn key_header(&self) -> Result<HeaderValue, CoreError> {
        sensitive_header(&self.api_key, Provider::Claude)
    }

    fn claude_file_get(&self, url: &str) -> Result<reqwest::RequestBuilder, CoreError> {
        Ok(self
            .client
            .get(url)
            .header("x-api-key", self.key_header()?)
            .header("anthropic-version", ANTHROPIC_API_VERSION))
    }

    async fn verify_remote_file(&self, file_id: &str) -> bool {
        let url = format!("{}/v1/files/{}", self.base_url, file_id.trim());
        let Ok(req) = self.claude_file_get(&url) else {
            return false;
        };
        let Ok(resp) = req.send().await else {
            return false;
        };
        let Some(resp) = resp.status().is_success().then_some(resp) else {
            return false;
        };
        let Ok(val) = resp.json::<Value>().await else {
            return false;
        };
        is_claude_file_unexpired(&val, Timestamp::now(), CLAUDE_LIVE_MIN_REMAINING)
    }

    async fn upload_remote_file(
        &self,
        filename: &str,
        bytes: &[u8],
        claude_mime: &str,
    ) -> Result<UploadReceipt, CoreError> {
        let safe_name = sanitize_claude_filename(filename);
        let part = Part::bytes(bytes.to_vec())
            .file_name(safe_name)
            .mime_str(claude_mime)
            .map_err(|err| make_provider_error(Provider::Claude, err.to_string()))?;
        let ttl_secs = CLAUDE_FILE_TTL.as_secs().to_string();
        let form = Form::new()
            .text("expires_in_seconds", ttl_secs)
            .part("file", part);
        let url = format!("{}/v1/files", self.base_url);

        let resp = self
            .client
            .post(&url)
            .header("x-api-key", self.key_header()?)
            .header("anthropic-version", ANTHROPIC_API_VERSION)
            .multipart(form)
            .send()
            .await
            .map_err(|err| format_reqwest_error(Provider::Claude, &err))?;
        let body = ensure_upload_ok(Provider::Claude, resp).await?;
        parse_claude_upload_receipt(&body)
    }

    async fn fetch_generated_file_name(&self, file_id: &str) -> Result<String, CoreError> {
        let url = format!("{}/v1/files/{}", self.base_url, file_id.trim());
        let resp = self
            .claude_file_get(&url)?
            .send()
            .await
            .map_err(|err| format_reqwest_error(Provider::Claude, &err))?;
        let body = ensure_claude_file_ok(resp)
            .await?
            .text()
            .await
            .unwrap_or_default();
        parse_claude_file_metadata(&body, file_id)
    }

    async fn download_generated_file_bytes(&self, file_id: &str) -> Result<Vec<u8>, CoreError> {
        let url = format!("{}/v1/files/{}/content", self.base_url, file_id.trim());
        let resp = self
            .claude_file_get(&url)?
            .send()
            .await
            .map_err(|err| format_reqwest_error(Provider::Claude, &err))?;
        let resp = ensure_claude_file_ok(resp).await?;
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|err| format_reqwest_error(Provider::Claude, &err))
    }

    async fn fetch_and_save_generated_file(
        &self,
        entry_name: &str,
        row_key: &str,
        file_id: &str,
    ) -> Result<RowFile, (Option<String>, CoreError)> {
        let name = self
            .fetch_generated_file_name(file_id)
            .await
            .map_err(|err| (None, err))?;
        let bytes = self
            .download_generated_file_bytes(file_id)
            .await
            .map_err(|err| (Some(name.clone()), err))?;
        self.artifacts
            .save_artifact(entry_name, row_key, file_id, &name, &bytes)
            .map_err(|err| (Some(name), err))
    }

    /// Lädt eine einzelne erzeugte Claude-Sandbox-Datei (mit `saved_artifact`-Cache-Prüfung).
    pub async fn download_generated_file(
        &self,
        entry_name: &str,
        row_key: &str,
        file_id: &str,
    ) -> RowFile {
        if let Some(existing) = self.artifacts.saved_artifact(entry_name, row_key, file_id) {
            return existing;
        }
        match self
            .fetch_and_save_generated_file(entry_name, row_key, file_id)
            .await
        {
            Ok(saved) => saved,
            Err((name, err)) => failed_claude_file(entry_name, row_key, file_id, name, &err),
        }
    }

    async fn download_generated_files(
        &self,
        request: &LiveChatRequest,
        file_ids: &[String],
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Vec<RowFile> {
        let (entry_name, row_key) = artifact_scope(request);
        let total = file_ids.len();
        let mut files = Vec::with_capacity(total);
        for (idx, file_id) in file_ids.iter().enumerate() {
            let _ = events.send(LiveChatStreamEvent::Progress {
                step: format!("Lade erzeugte Datei {}/{total} herunter …", idx + 1),
            });
            files.push(
                self.download_generated_file(entry_name, row_key, file_id)
                    .await,
            );
        }
        files
    }

    async fn post_messages_stream(
        &self,
        url: &str,
        body: &Value,
    ) -> Result<reqwest::Response, ClaudeAttemptError> {
        let key_header = self.key_header().map_err(ClaudeAttemptError::Fatal)?;
        self.streaming_client
            .post(url)
            .header("x-api-key", key_header)
            .header("anthropic-version", ANTHROPIC_API_VERSION)
            .header(ACCEPT, "text/event-stream")
            .json(body)
            .send()
            .await
            .map_err(|err| ClaudeAttemptError::Fatal(format_reqwest_error(Provider::Claude, &err)))
    }

    async fn send_stream_attempt(
        &self,
        url: &str,
        body: &Value,
        totals: &mut ClaudeTurnTotals,
        can_reset: bool,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<ClaudeSegmentResult, ClaudeAttemptError> {
        let response = self.post_messages_stream(url, body).await?;
        if !response.status().is_success() {
            return Err(map_http_error(response, can_reset).await);
        }
        let mut acc = ClaudeStreamAcc::new(totals, can_reset);
        let result =
            consume_sse_response(Provider::Claude, response, |ev| acc.apply_event(ev, events))
                .await;
        let saw_expired = acc.saw_expired_container_error;
        match result {
            Ok(()) => Ok(acc.finish()),
            Err(err) => Err(classify_sse_error(
                err,
                can_reset,
                saw_expired,
                totals.has_no_output(),
            )),
        }
    }
}

fn claude_file_error_code(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    parsed
        .get("error")?
        .get("details")?
        .get("error_code")?
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(ToOwned::to_owned)
}

fn format_claude_file_http_error(status: u16, body: &str) -> CoreError {
    let detail = extract_api_error_message(body);
    let code = claude_file_error_code(body);
    let message = match status {
        400 if code.as_deref() == Some("file_not_downloadable") => format!(
            "HTTP 400: Diese Datei ist bei Claude nicht zum Herunterladen freigegeben ({detail})."
        ),
        404 => {
            format!("HTTP 404: Datei bei Claude nicht gefunden oder bereits abgelaufen ({detail}).")
        }
        _ => format!("HTTP {status}: {detail}"),
    };
    make_provider_error(Provider::Claude, message)
}

async fn ensure_claude_file_ok(resp: reqwest::Response) -> Result<reqwest::Response, CoreError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let body = resp.text().await.unwrap_or_default();
    Err(format_claude_file_http_error(status.as_u16(), &body))
}

fn parse_claude_file_metadata(body: &str, file_id: &str) -> Result<String, CoreError> {
    let val: Value = serde_json::from_str(body)
        .map_err(|err| make_provider_error(Provider::Claude, format!("Ungültiges JSON: {err}")))?;
    if val.get("downloadable").and_then(Value::as_bool) == Some(false) {
        return Err(make_provider_error(
            Provider::Claude,
            "HTTP 400: Diese Datei ist bei Claude nicht zum Herunterladen freigegeben (file_not_downloadable).",
        ));
    }
    Ok(non_empty_str(&val, "filename")
        .unwrap_or(file_id)
        .to_string())
}

fn failed_claude_file(
    entry_name: &str,
    row_key: &str,
    file_id: &str,
    name: Option<String>,
    err: &CoreError,
) -> RowFile {
    let reason = mask_secrets(&err.to_string());
    tracing::warn!(
        entry = entry_name,
        row = row_key,
        id = file_id,
        error = %reason,
        "Claude: Die erzeugte Sandbox-Datei ließ sich nicht herunterladen"
    );
    RowFile {
        id: file_id.to_string(),
        name,
        path: None,
        size: None,
        error: Some(reason),
    }
}

const CLAUDE_MIME_MAP: &[(&str, &str)] = &[
    ("application/pdf", "application/pdf"),
    (
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    ("application/vnd.ms-excel", "application/vnd.ms-excel"),
    (
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    (
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    ("image/png", "image/png"),
    ("image/jpeg", "image/jpeg"),
    ("image/webp", "image/webp"),
];

const CLAUDE_CONTAINER_UPLOAD_MIMES: &[&str] = &[
    "text/csv",
    "text/tab-separated-values",
    "application/json",
    "application/xml",
    "text/xml",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.ms-excel",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
];

fn is_claude_container_upload_mime(mime: &str) -> bool {
    let normalized = mime.trim().to_ascii_lowercase();
    CLAUDE_CONTAINER_UPLOAD_MIMES.contains(&normalized.as_str())
}

fn uses_container_upload(file: &UploadedFile, enable_code_execution: bool) -> bool {
    enable_code_execution
        && (is_claude_container_upload_file(&file.original_name)
            || is_claude_container_upload_mime(&file.mime_type))
}

fn claude_mime_for(canonical_mime: &str) -> &'static str {
    CLAUDE_MIME_MAP
        .iter()
        .find(|(k, _)| *k == canonical_mime)
        .map_or_else(
            || {
                if canonical_mime.starts_with("image/") {
                    "image/png"
                } else {
                    "text/plain"
                }
            },
            |(_, v)| *v,
        )
}

const FORBIDDEN_CLAUDE_NAME_CHARS: &str = "<>:\"|?*\\/";

pub(crate) fn sanitize_claude_filename(raw: &str) -> String {
    let leaf = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(raw);
    let cleaned: String = leaf
        .chars()
        .map(|ch| {
            if FORBIDDEN_CLAUDE_NAME_CHARS.contains(ch) || ch.is_control() {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "datei.txt".to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_claude_file_unexpired(val: &Value, now: Timestamp, min_remaining: SignedDuration) -> bool {
    val.get("expires_at")
        .and_then(Value::as_str)
        .and_then(|raw| raw.parse::<Timestamp>().ok())
        .is_none_or(|exp| exp.duration_since(now) >= min_remaining)
}

fn parse_claude_upload_receipt(body: &str) -> Result<UploadReceipt, CoreError> {
    let (val, id) = require_upload_id(Provider::Claude, body)?;
    let expires_at = val
        .get("expires_at")
        .and_then(Value::as_str)
        .and_then(|raw| raw.parse::<Timestamp>().ok())
        .or_else(|| Timestamp::now().checked_add(CLAUDE_FILE_TTL).ok());
    Ok(UploadReceipt {
        remote_file_id: id,
        expires_at,
    })
}

fn claude_file_part(file: &UploadedFile, enable_code_execution: bool) -> Value {
    if uses_container_upload(file, enable_code_execution) {
        return json!({ "type": "container_upload", "file_id": file.id });
    }
    let block_type = if mime_kind(&file.mime_type) == FileKind::Image {
        "image"
    } else {
        "document"
    };
    json!({ "type": block_type, "source": { "type": "file", "file_id": file.id } })
}

fn validate_claude_request_files(request: &LiveChatRequest) -> Result<(), CoreError> {
    if request.files.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = request
        .files
        .iter()
        .map(|f| f.original_name.clone())
        .collect();
    let problems = validate_files_for_provider_with_options(
        Provider::Claude,
        &names,
        request.enable_code_execution,
    );
    if problems.is_empty() {
        Ok(())
    } else {
        Err(CoreError::Validation(problems.join("\n")))
    }
}

fn build_claude_message(
    msg: &LiveChatMessage,
    files: Option<&[UploadedFile]>,
    enable_prompt_cache: bool,
    enable_code_execution: bool,
) -> Value {
    let role = match msg.role {
        LiveChatRole::User => "user",
        LiveChatRole::Assistant => "assistant",
    };
    if let Some(attached) = files.filter(|list| !list.is_empty()) {
        let mut content: Vec<Value> = attached
            .iter()
            .map(|file| claude_file_part(file, enable_code_execution))
            .collect();
        if enable_prompt_cache && let Some(last) = content.last_mut().and_then(Value::as_object_mut)
        {
            last.insert(
                "cache_control".to_string(),
                json!({ "type": "ephemeral", "ttl": CLAUDE_CACHE_TTL }),
            );
        }
        content.push(json!({ "type": "text", "text": msg.text }));
        return json!({ "role": role, "content": content });
    }
    json!({ "role": role, "content": msg.text })
}

pub(crate) fn build_claude_stream_body(request: &LiveChatRequest) -> Value {
    let messages = map_messages_with_files(request, |msg, files| {
        build_claude_message(
            msg,
            files,
            request.enable_prompt_cache,
            request.enable_code_execution,
        )
    });

    let mut body = serde_json::Map::new();
    body.insert("model".to_string(), json!(request.model));
    body.insert("max_tokens".to_string(), json!(request.max_output_tokens));
    body.insert("stream".to_string(), json!(true));
    body.insert(
        "thinking".to_string(),
        json!({ "type": "adaptive", "display": "summarized" }),
    );
    if !request.system.trim().is_empty() {
        body.insert("system".to_string(), json!(request.system));
    }
    if let Some(level) = custom_effort(request.thinking_effort.as_deref()) {
        body.insert("output_config".to_string(), json!({ "effort": level }));
    }
    if request.enable_code_execution {
        body.insert(
            "tools".to_string(),
            json!([{ "type": CLAUDE_CODE_EXECUTION_TOOL_TYPE, "name": "code_execution" }]),
        );
        if let Some(cid) = clean_container_id(request.container_id.as_deref()) {
            body.insert("container".to_string(), json!(cid));
        }
    }
    body.insert("messages".to_string(), Value::Array(messages));
    Value::Object(body)
}

async fn map_http_error(response: reqwest::Response, can_reset: bool) -> ClaudeAttemptError {
    let status = response.status().as_u16();
    let err_body = response.text().await.unwrap_or_default();
    if can_reset && is_expired_container_http_error(status, &err_body) {
        return ClaudeAttemptError::ExpiredContainer;
    }
    ClaudeAttemptError::Fatal(make_provider_error(
        Provider::Claude,
        format!("HTTP {status}: {}", extract_api_error_message(&err_body)),
    ))
}

fn classify_sse_error(
    err: CoreError,
    can_reset: bool,
    saw_expired: bool,
    no_output: bool,
) -> ClaudeAttemptError {
    if [can_reset, saw_expired, no_output].into_iter().all(|ok| ok) {
        ClaudeAttemptError::ExpiredContainer
    } else {
        ClaudeAttemptError::Fatal(err)
    }
}

fn can_reset_container(body: &Value, totals: &ClaudeTurnTotals, retried: bool) -> bool {
    [
        totals.continuations == 0,
        !retried,
        totals.has_no_output(),
        body.get("container").is_some(),
    ]
    .into_iter()
    .all(|ok| ok)
}

fn maybe_continue_pause_turn(
    segment: ClaudeSegmentResult,
    body: &mut Value,
    totals: &mut ClaudeTurnTotals,
    enable_code_execution: bool,
    events: &UnboundedSender<LiveChatStreamEvent>,
) -> bool {
    let should_continue = [
        segment.stop_reason == "pause_turn",
        totals.continuations < CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS,
        !segment.content_blocks.is_empty(),
    ]
    .into_iter()
    .all(|ok| ok);
    if !should_continue {
        return false;
    }
    prepare_pause_turn_continuation(
        body,
        totals,
        segment.content_blocks,
        enable_code_execution,
        events,
    );
    true
}

fn clean_container_id(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn reset_expired_container_request(
    body: &mut Value,
    totals: &mut ClaudeTurnTotals,
    events: &UnboundedSender<LiveChatStreamEvent>,
) {
    totals.invalidate_container(events);
    if let Some(obj) = body.as_object_mut() {
        obj.remove("container");
    }
    let _ = events.send(LiveChatStreamEvent::Progress {
        step: "Sandbox-Container abgelaufen oder nicht verfügbar – starte neuen Container …"
            .to_string(),
    });
}

fn prepare_pause_turn_continuation(
    body: &mut Value,
    totals: &mut ClaudeTurnTotals,
    content_blocks: Vec<Value>,
    enable_code_execution: bool,
    events: &UnboundedSender<LiveChatStreamEvent>,
) {
    totals.prepare_continuation();
    let count = totals.continuations;
    let _ = events.send(LiveChatStreamEvent::Progress {
        step: format!(
            "Claude pausiert Zwischenschritt – setze Ausführung fort ({count}/{CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS}) …"
        ),
    });
    let Some(obj) = body.as_object_mut() else {
        return;
    };
    if let Some(messages) = obj.get_mut("messages").and_then(Value::as_array_mut) {
        messages.push(json!({ "role": "assistant", "content": content_blocks }));
    }
    if enable_code_execution && let Some(ref cid) = totals.container_id {
        obj.insert("container".to_string(), json!(cid));
    }
}

#[async_trait]
impl LiveChatProvider for ClaudeLiveChatProvider {
    fn provider(&self) -> Provider {
        Provider::Claude
    }

    async fn upload_file(
        &self,
        filename: &str,
        bytes: &[u8],
        _mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        let problems = validate_files_for_provider_with_options(
            Provider::Claude,
            &[filename.to_string()],
            true,
        );
        if !problems.is_empty() {
            return Err(CoreError::Validation(problems.join("\n")));
        }
        let (_kind, canonical_mime) = classify_file(filename)?;
        let claude_mime = claude_mime_for(canonical_mime);
        let cache = SharedCacheRef(Arc::clone(&self.cache));
        let req = FileUploadRequest {
            provider: Provider::Claude,
            original_name: filename,
            mime_type: claude_mime,
            bytes,
            min_remaining_ttl: CLAUDE_LIVE_MIN_REMAINING,
        };
        get_or_upload_file(
            &cache,
            req,
            Timestamp::now(),
            |cached| {
                let id = cached.remote_file_id.clone();
                async move { self.verify_remote_file(&id).await }
            },
            || self.upload_remote_file(filename, bytes, claude_mime),
        )
        .await
    }

    async fn send_message_stream(
        &self,
        request: LiveChatRequest,
        events: UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        validate_live_request(&request)?;
        validate_claude_request_files(&request)?;
        let started = Instant::now();
        let prompt = last_user_prompt(&request);
        let url = format!("{}/v1/messages", self.base_url);
        let mut body = build_claude_stream_body(&request);
        let initial_container = request
            .enable_code_execution
            .then(|| clean_container_id(request.container_id.as_deref()))
            .flatten();
        let mut totals = ClaudeTurnTotals::new(&request.model, initial_container);
        let mut retried_expired = false;

        loop {
            let can_reset = can_reset_container(&body, &totals, retried_expired);
            match self
                .send_stream_attempt(&url, &body, &mut totals, can_reset, &events)
                .await
            {
                Ok(seg) => {
                    if !maybe_continue_pause_turn(
                        seg,
                        &mut body,
                        &mut totals,
                        request.enable_code_execution,
                        &events,
                    ) {
                        break;
                    }
                }
                Err(ClaudeAttemptError::ExpiredContainer) => {
                    retried_expired = true;
                    reset_expired_container_request(&mut body, &mut totals, &events);
                }
                Err(ClaudeAttemptError::Fatal(err)) => {
                    return Err(emit_stream_failed(&events, Provider::Claude, err));
                }
            }
        }

        let files = self
            .download_generated_files(&request, &totals.file_ids, &events)
            .await;
        let row = totals.into_row(prompt, elapsed_secs(started), files);
        let _ = events.send(LiveChatStreamEvent::Completed { row: Box::new(row) });
        Ok(())
    }

    async fn download_artifact(
        &self,
        entry_name: &str,
        row_key: &str,
        file_id: &str,
    ) -> Result<RowFile, CoreError> {
        Ok(self
            .download_generated_file(entry_name, row_key, file_id)
            .await)
    }
}
