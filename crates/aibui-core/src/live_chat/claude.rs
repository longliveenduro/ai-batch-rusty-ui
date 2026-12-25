//! Anthropic-Claude-Implementierung von [`LiveChatProvider`] (`/v1/messages` SSE & `/v1/files`).

use std::collections::HashSet;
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
use crate::live_chat::sse::{SseEvent, consume_sse_response};
use crate::live_chat::{
    artifact_scope, copy_non_empty_str, custom_effort, default_finish_reason, elapsed_secs,
    emit_stream_failed, ensure_upload_ok, extract_api_error_message, extract_nested_error,
    last_user_prompt, make_provider_error, map_messages_with_files, non_empty_str,
    non_empty_string, parse_sse_json, push_text_with_sep, push_thinking_chunk, require_upload_id,
    sensitive_header, validate_live_request,
};
use crate::logging::mask_secrets;
use crate::provider::{
    FileKind, LiveChatMessage, LiveChatProvider, LiveChatRequest, LiveChatRole,
    LiveChatStreamEvent, Provider, UploadedFile, classify_file, mime_kind,
    validate_files_for_provider,
};
use crate::records::{JobRow, RowFile, TokenUsage};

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

const CLAUDE_LIVE_MIN_REMAINING: SignedDuration = SignedDuration::from_mins(5);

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
    ("image/png", "image/png"),
    ("image/jpeg", "image/jpeg"),
    ("image/webp", "image/webp"),
];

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

fn claude_file_part(file: &UploadedFile) -> Value {
    let block_type = if mime_kind(&file.mime_type) == FileKind::Image {
        "image"
    } else {
        "document"
    };
    json!({ "type": block_type, "source": { "type": "file", "file_id": file.id } })
}

fn build_claude_message(
    msg: &LiveChatMessage,
    files: Option<&[UploadedFile]>,
    enable_prompt_cache: bool,
) -> Value {
    let role = match msg.role {
        LiveChatRole::User => "user",
        LiveChatRole::Assistant => "assistant",
    };
    if let Some(attached) = files.filter(|list| !list.is_empty()) {
        let mut content: Vec<Value> = attached.iter().map(claude_file_part).collect();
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
        build_claude_message(msg, files, request.enable_prompt_cache)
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
    }
    body.insert("messages".to_string(), Value::Array(messages));
    Value::Object(body)
}

fn claude_finish_reason(stop_reason: &str) -> String {
    match stop_reason {
        "end_turn" => "STOP".to_string(),
        "max_tokens" => "MAX_TOKENS".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

fn merge_usage_object(target: &mut serde_json::Map<String, Value>, source: &Value) {
    if let Some(src) = source.as_object() {
        for (k, v) in src {
            if v.is_null() && target.get(k).is_some_and(|existing| !existing.is_null()) {
                continue;
            }
            target.insert(k.clone(), v.clone());
        }
    }
}

fn cache_creation_detail_sum(raw: &Value) -> u64 {
    let Some(detail) = raw.get("cache_creation").and_then(Value::as_object) else {
        return 0;
    };
    let five = detail
        .get("ephemeral_5m_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let hour = detail
        .get("ephemeral_1h_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    five.saturating_add(hour)
}

fn build_claude_token_usage(raw_map: serde_json::Map<String, Value>) -> TokenUsage {
    let raw = Value::Object(raw_map);
    let pick = |k: &str| raw.get(k).and_then(Value::as_u64).unwrap_or(0);
    let cached = pick("cache_read_input_tokens");
    let created = pick("cache_creation_input_tokens").max(cache_creation_detail_sum(&raw));
    let input = pick("input_tokens")
        .saturating_add(cached)
        .saturating_add(created);
    let thinking = raw
        .get("output_tokens_details")
        .and_then(|d| d.get("thinking_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_total = pick("output_tokens");
    TokenUsage {
        input,
        cached,
        thinking,
        output: output_total.saturating_sub(thinking),
        tool: 0,
        raw,
    }
}

fn extract_tool_result_file_ids(block: &Value) -> Vec<String> {
    const TOOL_RESULT_TYPES: &[&str] = &[
        "bash_code_execution_tool_result",
        "code_execution_tool_result",
    ];
    let is_result = block
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| TOOL_RESULT_TYPES.contains(&kind));
    let outputs = is_result
        .then(|| {
            block
                .get("content")
                .and_then(|c| c.get("content"))
                .and_then(Value::as_array)
        })
        .flatten();
    outputs
        .into_iter()
        .flatten()
        .filter_map(|item| non_empty_str(item, "file_id").map(ToOwned::to_owned))
        .collect()
}

struct ClaudeStreamAcc {
    text: String,
    thinking: String,
    pending_text_sep: bool,
    file_ids: Vec<String>,
    seen_file_ids: HashSet<String>,
    model: String,
    stop_reason: String,
    usage_raw: serde_json::Map<String, Value>,
}

impl ClaudeStreamAcc {
    fn new(default_model: &str) -> Self {
        Self {
            text: String::new(),
            thinking: String::new(),
            pending_text_sep: false,
            file_ids: Vec::new(),
            seen_file_ids: HashSet::new(),
            model: default_model.to_string(),
            stop_reason: String::new(),
            usage_raw: serde_json::Map::new(),
        }
    }

    fn apply_content_block_start(&mut self, value: &Value) {
        let Some(block) = value.get("content_block") else {
            return;
        };
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        if kind.contains("tool") && !self.text.is_empty() {
            self.pending_text_sep = true;
        }
        for file_id in extract_tool_result_file_ids(block) {
            if self.seen_file_ids.insert(file_id.clone()) {
                self.file_ids.push(file_id);
            }
        }
    }

    fn apply_content_delta(
        &mut self,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let Some(delta) = value.get("delta") else {
            return;
        };
        let kind = delta.get("type").and_then(Value::as_str);
        if kind == Some("thinking_delta") {
            let chunk = delta.get("thinking").and_then(Value::as_str).unwrap_or("");
            push_thinking_chunk(&mut self.thinking, chunk, events);
        } else if kind == Some("text_delta") {
            let chunk = delta.get("text").and_then(Value::as_str).unwrap_or("");
            push_text_with_sep(&mut self.text, &mut self.pending_text_sep, chunk, events);
        }
    }

    fn apply_message_start(&mut self, value: &Value) {
        let msg = value.get("message").unwrap_or(&Value::Null);
        copy_non_empty_str(&mut self.model, msg, "model");
        self.merge_usage(msg.get("usage"));
    }

    fn apply_message_delta(&mut self, value: &Value) {
        if let Some(delta) = value.get("delta") {
            copy_non_empty_str(&mut self.stop_reason, delta, "stop_reason");
        }
        self.merge_usage(value.get("usage"));
    }

    fn merge_usage(&mut self, usage: Option<&Value>) {
        if let Some(src) = usage {
            merge_usage_object(&mut self.usage_raw, src);
        }
    }

    fn apply_event(
        &mut self,
        ev: SseEvent,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        let trimmed = ev.data.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let value = parse_sse_json(Provider::Claude, trimmed)?;
        let kind = ev
            .event
            .as_deref()
            .or_else(|| value.get("type").and_then(Value::as_str))
            .unwrap_or("");
        match kind {
            "message_start" => self.apply_message_start(&value),
            "content_block_start" => self.apply_content_block_start(&value),
            "content_block_delta" => self.apply_content_delta(&value, events),
            "message_delta" => self.apply_message_delta(&value),
            "error" => {
                let msg = extract_nested_error(&value)
                    .unwrap_or_else(|| "Die Claude-Antwort ist fehlgeschlagen.".to_string());
                return Err(make_provider_error(Provider::Claude, msg));
            }
            _ => {}
        }
        Ok(())
    }

    fn into_row(self, prompt: String, secs: Option<u64>, files: Vec<RowFile>) -> JobRow {
        let finish = default_finish_reason(claude_finish_reason(&self.stop_reason));
        let error = if self.stop_reason == "refusal" && self.text.is_empty() {
            Some(json!("Das Modell hat die Antwort abgelehnt."))
        } else if self.text.is_empty() && files.is_empty() {
            Some(json!(format!("Keine Antwort (Abschlussgrund: {finish})")))
        } else {
            None
        };
        JobRow {
            key: String::new(),
            prompt,
            text: self.text,
            thinking: non_empty_string(self.thinking),
            model: self.model,
            finish,
            usage: build_claude_token_usage(self.usage_raw),
            error,
            secs,
            files,
        }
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
        let problems = validate_files_for_provider(Provider::Claude, &[filename.to_string()]);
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
        let started = Instant::now();
        let prompt = last_user_prompt(&request);
        let url = format!("{}/v1/messages", self.base_url);
        let body = build_claude_stream_body(&request);
        let req_builder = self
            .streaming_client
            .post(&url)
            .header("x-api-key", self.key_header()?)
            .header("anthropic-version", ANTHROPIC_API_VERSION)
            .header(ACCEPT, "text/event-stream");

        let response = req_builder.json(&body).send().await.map_err(|err| {
            emit_stream_failed(
                &events,
                Provider::Claude,
                format_reqwest_error(Provider::Claude, &err),
            )
        })?;

        let mut acc = ClaudeStreamAcc::new(&request.model);
        let result = consume_sse_response(Provider::Claude, response, |ev| {
            acc.apply_event(ev, &events)
        })
        .await;

        if let Err(err) = result {
            return Err(emit_stream_failed(&events, Provider::Claude, err));
        }

        let files = self
            .download_generated_files(&request, &acc.file_ids, &events)
            .await;
        let row = acc.into_row(prompt, elapsed_secs(started), files);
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
