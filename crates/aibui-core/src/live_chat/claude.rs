//! Anthropic-Claude-Implementierung von [`LiveChatProvider`] (`/v1/messages` SSE & `/v1/files`).

use std::path::Path;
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
use crate::file_cache::{
    CLAUDE_FILE_TTL, FileCacheStore, FileUploadRequest, UploadReceipt, get_or_upload_file,
};
use crate::gemini::SharedCacheRef;
use crate::http::{HttpClientConfig, build_http_client, format_reqwest_error};
use crate::live_chat::sse::{SseEvent, consume_sse_response};
use crate::live_chat::{
    copy_non_empty_str, custom_effort, default_finish_reason, elapsed_secs, emit_stream_failed,
    ensure_upload_ok, extract_nested_error, last_user_prompt, make_provider_error,
    map_messages_with_files, non_empty_string, parse_sse_json, push_text_chunk,
    push_thinking_chunk, require_upload_id, sensitive_header, validate_live_request,
};
use crate::provider::{
    FileKind, LiveChatMessage, LiveChatProvider, LiveChatRequest, LiveChatRole,
    LiveChatStreamEvent, Provider, UploadedFile, classify_file, mime_kind,
    validate_files_for_provider,
};
use crate::records::{JobRow, TokenUsage};

/// Standard-Basis-URL der Anthropic REST API.
pub const DEFAULT_CLAUDE_BASE_URL: &str = "https://api.anthropic.com";

/// API-Version für Anthropic `/v1/messages` und `/v1/files`.
pub const ANTHROPIC_API_VERSION: &str = "2023-06-01";

/// Beta-Header für die Anthropic Files API.
pub const ANTHROPIC_FILES_BETA: &str = "files-api-2025-04-14";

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
}

impl ClaudeLiveChatProvider {
    pub fn new(
        api_key: impl Into<String>,
        cache: Arc<dyn FileCacheStore>,
    ) -> Result<Self, CoreError> {
        Self::with_config(api_key, ClaudeLiveChatConfig::default(), cache)
    }

    pub fn with_config(
        api_key: impl Into<String>,
        config: ClaudeLiveChatConfig,
        cache: Arc<dyn FileCacheStore>,
    ) -> Result<Self, CoreError> {
        let client = build_http_client(&config.http)?;
        let streaming_client = build_http_client(&config.streaming_http)?;
        Ok(Self {
            client,
            streaming_client,
            base_url: config.base_url.trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            cache,
        })
    }

    fn key_header(&self) -> Result<HeaderValue, CoreError> {
        sensitive_header(&self.api_key, Provider::Claude)
    }

    async fn verify_remote_file(&self, file_id: &str) -> bool {
        let Ok(key) = self.key_header() else {
            return false;
        };
        let url = format!("{}/v1/files/{}", self.base_url, file_id.trim());
        let Ok(resp) = self
            .client
            .get(&url)
            .header("x-api-key", key)
            .header("anthropic-version", ANTHROPIC_API_VERSION)
            .header("anthropic-beta", ANTHROPIC_FILES_BETA)
            .send()
            .await
        else {
            return false;
        };
        resp.status().is_success()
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
        let form = Form::new().part("file", part);
        let url = format!("{}/v1/files", self.base_url);

        let resp = self
            .client
            .post(&url)
            .header("x-api-key", self.key_header()?)
            .header("anthropic-version", ANTHROPIC_API_VERSION)
            .header("anthropic-beta", ANTHROPIC_FILES_BETA)
            .multipart(form)
            .send()
            .await
            .map_err(|err| format_reqwest_error(Provider::Claude, &err))?;
        let body = ensure_upload_ok(Provider::Claude, resp).await?;
        parse_claude_upload_receipt(&body)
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

fn build_claude_message(msg: &LiveChatMessage, files: Option<&[UploadedFile]>) -> Value {
    let role = match msg.role {
        LiveChatRole::User => "user",
        LiveChatRole::Assistant => "assistant",
    };
    if let Some(attached) = files.filter(|list| !list.is_empty()) {
        let mut content: Vec<Value> = attached.iter().map(claude_file_part).collect();
        content.push(json!({ "type": "text", "text": msg.text }));
        return json!({ "role": role, "content": content });
    }
    json!({ "role": role, "content": msg.text })
}

pub(crate) fn build_claude_stream_body(request: &LiveChatRequest) -> Value {
    let messages = map_messages_with_files(request, build_claude_message);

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
            target.insert(k.clone(), v.clone());
        }
    }
}

fn build_claude_token_usage(raw_map: serde_json::Map<String, Value>) -> TokenUsage {
    let raw = Value::Object(raw_map);
    let pick = |k: &str| raw.get(k).and_then(Value::as_u64).unwrap_or(0);
    let cached = pick("cache_read_input_tokens");
    let input = pick("input_tokens")
        .saturating_add(cached)
        .saturating_add(pick("cache_creation_input_tokens"));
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

struct ClaudeStreamAcc {
    text: String,
    thinking: String,
    model: String,
    stop_reason: String,
    usage_raw: serde_json::Map<String, Value>,
}

impl ClaudeStreamAcc {
    fn new(default_model: &str) -> Self {
        Self {
            text: String::new(),
            thinking: String::new(),
            model: default_model.to_string(),
            stop_reason: String::new(),
            usage_raw: serde_json::Map::new(),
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
            push_text_chunk(&mut self.text, chunk, events);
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

    fn into_row(self, prompt: String, secs: Option<u64>) -> JobRow {
        let finish = default_finish_reason(claude_finish_reason(&self.stop_reason));
        let error = if self.stop_reason == "refusal" && self.text.is_empty() {
            Some(json!("Das Modell hat die Antwort abgelehnt."))
        } else if self.text.is_empty() {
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
            files: Vec::new(),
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
        let mut req_builder = self
            .streaming_client
            .post(&url)
            .header("x-api-key", self.key_header()?)
            .header("anthropic-version", ANTHROPIC_API_VERSION)
            .header(ACCEPT, "text/event-stream");
        if !request.files.is_empty() {
            req_builder = req_builder.header("anthropic-beta", ANTHROPIC_FILES_BETA);
        }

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

        let row = acc.into_row(prompt, elapsed_secs(started));
        let _ = events.send(LiveChatStreamEvent::Completed { row: Box::new(row) });
        Ok(())
    }
}
