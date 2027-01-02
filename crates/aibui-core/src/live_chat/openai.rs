//! OpenAI-Implementierung von [`LiveChatProvider`] (`/v1/responses` SSE & `/v1/files`).

use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};
use reqwest::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::CoreError;
use crate::file_cache::{
    FileCacheStore, FileUploadRequest, OPENAI_FILE_TTL, UploadReceipt, get_or_upload_file,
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

/// Standard-Basis-URL der OpenAI REST API.
pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com";

/// Konfiguration für [`OpenAiLiveChatProvider`] (auch wiederverwendbar in Issue #4).
#[derive(Debug, Clone)]
pub struct OpenAiLiveChatConfig {
    pub base_url: String,
    pub http: HttpClientConfig,
    pub streaming_http: HttpClientConfig,
}

impl Default for OpenAiLiveChatConfig {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_OPENAI_BASE_URL.to_string(),
            http: HttpClientConfig::default(),
            streaming_http: HttpClientConfig::streaming(),
        }
    }
}

/// Streaming-Chat-Client und Files-API-Uploader für OpenAI (`/v1/responses`).
pub struct OpenAiLiveChatProvider {
    client: Client,
    streaming_client: Client,
    base_url: String,
    api_key: String,
    cache: Arc<dyn FileCacheStore>,
}

impl OpenAiLiveChatProvider {
    pub fn new(
        api_key: impl Into<String>,
        cache: Arc<dyn FileCacheStore>,
    ) -> Result<Self, CoreError> {
        Self::with_config(api_key, OpenAiLiveChatConfig::default(), cache)
    }

    pub fn with_config(
        api_key: impl Into<String>,
        config: OpenAiLiveChatConfig,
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

    fn auth_header(&self) -> Result<reqwest::header::HeaderValue, CoreError> {
        sensitive_header(&format!("Bearer {}", self.api_key), Provider::OpenAi)
    }

    async fn verify_remote_file(&self, file_id: &str) -> bool {
        let Ok(auth) = self.auth_header() else {
            return false;
        };
        let url = format!("{}/v1/files/{}", self.base_url, file_id.trim());
        let Ok(resp) = self
            .client
            .get(&url)
            .header(AUTHORIZATION, auth)
            .send()
            .await
        else {
            return false;
        };
        if !resp.status().is_success() {
            return false;
        }
        let Ok(val) = resp.json::<Value>().await else {
            return false;
        };
        val.get("status").and_then(Value::as_str) != Some("error")
    }

    async fn upload_remote_file(
        &self,
        filename: &str,
        bytes: &[u8],
        mime_type: &str,
        kind: FileKind,
    ) -> Result<UploadReceipt, CoreError> {
        let purpose = if kind == FileKind::Image {
            "vision"
        } else {
            "user_data"
        };
        let part = Part::bytes(bytes.to_vec())
            .file_name(filename.to_string())
            .mime_str(mime_type)
            .map_err(|err| make_provider_error(Provider::OpenAi, err.to_string()))?;
        let ttl_secs = OPENAI_FILE_TTL.as_secs().to_string();
        let form = Form::new()
            .text("purpose", purpose)
            .text("expires_after[anchor]", "created_at")
            .text("expires_after[seconds]", ttl_secs)
            .part("file", part);

        let url = format!("{}/v1/files", self.base_url);
        let resp = self
            .client
            .post(&url)
            .header(AUTHORIZATION, self.auth_header()?)
            .multipart(form)
            .send()
            .await
            .map_err(|err| format_reqwest_error(Provider::OpenAi, &err))?;
        let body = ensure_upload_ok(Provider::OpenAi, resp).await?;
        parse_openai_upload_receipt(&body)
    }
}

fn parse_openai_upload_receipt(body: &str) -> Result<UploadReceipt, CoreError> {
    let (val, id) = require_upload_id(Provider::OpenAi, body)?;
    let expires_at = val
        .get("expires_at")
        .and_then(Value::as_i64)
        .and_then(|secs| Timestamp::from_second(secs).ok())
        .or_else(|| Timestamp::now().checked_add(OPENAI_FILE_TTL).ok());
    Ok(UploadReceipt {
        remote_file_id: id,
        expires_at,
    })
}

fn openai_file_part(file: &UploadedFile) -> Value {
    let part_type = if mime_kind(&file.mime_type) == FileKind::Image {
        "input_image"
    } else {
        "input_file"
    };
    json!({ "type": part_type, "file_id": file.id })
}

fn build_openai_input_item(msg: &LiveChatMessage, files: Option<&[UploadedFile]>) -> Value {
    match msg.role {
        LiveChatRole::User => {
            let mut content: Vec<Value> =
                files.unwrap_or(&[]).iter().map(openai_file_part).collect();
            content.push(json!({ "type": "input_text", "text": msg.text }));
            json!({ "role": "user", "content": content })
        }
        LiveChatRole::Assistant => json!({
            "role": "assistant",
            "content": [{ "type": "output_text", "text": msg.text }],
        }),
    }
}

pub(crate) fn build_openai_stream_body(request: &LiveChatRequest) -> Value {
    let input = map_messages_with_files(request, build_openai_input_item);

    let reasoning = match custom_effort(request.thinking_effort.as_deref()) {
        Some("none") => json!({ "effort": "none" }),
        Some(level) => json!({ "effort": level, "summary": "auto" }),
        None => json!({ "summary": "auto" }),
    };

    let mut body = serde_json::Map::new();
    body.insert("model".to_string(), json!(request.model));
    body.insert("stream".to_string(), json!(true));
    body.insert(
        "max_output_tokens".to_string(),
        json!(request.max_output_tokens),
    );
    body.insert("reasoning".to_string(), reasoning);
    if !request.system.trim().is_empty() {
        body.insert("instructions".to_string(), json!(request.system));
    }
    body.insert("input".to_string(), Value::Array(input));
    Value::Object(body)
}

fn parse_openai_usage(usage_val: &Value) -> TokenUsage {
    let input = usage_val
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cached = usage_val
        .get("input_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let thinking = usage_val
        .get("output_tokens_details")
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let raw_output = usage_val
        .get("output_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    TokenUsage {
        input,
        cached,
        thinking,
        output: raw_output.saturating_sub(thinking),
        tool: 0,
        raw: usage_val.clone(),
    }
}

fn fill_if_empty(target: &mut String, fallback: String) {
    if target.is_empty() && !fallback.is_empty() {
        *target = fallback;
    }
}

fn openai_finish_reason(response: &Value) -> String {
    match response.get("status").and_then(Value::as_str) {
        Some("completed") => "STOP".to_string(),
        Some("incomplete") => {
            let reason = response
                .get("incomplete_details")
                .and_then(|d| d.get("reason"))
                .and_then(Value::as_str);
            if reason == Some("max_output_tokens") {
                "MAX_TOKENS".to_string()
            } else {
                reason.unwrap_or("INCOMPLETE").to_ascii_uppercase()
            }
        }
        Some(other) => other.to_ascii_uppercase(),
        None => "STOP".to_string(),
    }
}

fn extract_openai_output_fallback(response: &Value) -> (String, String) {
    let mut texts = Vec::new();
    let mut refusals = Vec::new();
    let Some(items) = response.get("output").and_then(Value::as_array) else {
        return (String::new(), String::new());
    };
    for part in items
        .iter()
        .filter(|i| i.get("type").and_then(Value::as_str) == Some("message"))
        .filter_map(|i| i.get("content").and_then(Value::as_array))
        .flatten()
    {
        match part.get("type").and_then(Value::as_str) {
            Some("output_text") => {
                if let Some(t) = part.get("text").and_then(Value::as_str) {
                    texts.push(t);
                }
            }
            Some("refusal") => {
                if let Some(r) = part.get("refusal").and_then(Value::as_str) {
                    refusals.push(r);
                }
            }
            _ => {}
        }
    }
    (texts.join(""), refusals.join(" ").trim().to_string())
}

struct OpenAiStreamAcc {
    text: String,
    thinking: String,
    pending_thinking_sep: bool,
    refusal: String,
    model: String,
    finish: String,
    usage: TokenUsage,
}

impl OpenAiStreamAcc {
    fn new(default_model: &str) -> Self {
        Self {
            text: String::new(),
            thinking: String::new(),
            pending_thinking_sep: false,
            refusal: String::new(),
            model: default_model.to_string(),
            finish: String::new(),
            usage: TokenUsage::default(),
        }
    }

    fn push_thinking(&mut self, delta: &str, events: &UnboundedSender<LiveChatStreamEvent>) {
        if delta.is_empty() {
            return;
        }
        let needs_sep = self.pending_thinking_sep && !self.thinking.is_empty();
        self.pending_thinking_sep = false;
        if needs_sep {
            let chunk = format!("\n\n{delta}");
            push_thinking_chunk(&mut self.thinking, &chunk, events);
        } else {
            push_thinking_chunk(&mut self.thinking, delta, events);
        }
    }

    fn apply_delta_event(
        &mut self,
        event_type: &str,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let delta = value.get("delta").and_then(Value::as_str).unwrap_or("");
        match event_type {
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                self.push_thinking(delta, events);
            }
            "response.reasoning_summary_part.done" => {
                self.pending_thinking_sep = !self.thinking.is_empty();
            }
            "response.output_text.delta" => push_text_chunk(&mut self.text, delta, events),
            "response.refusal.delta" => self.refusal.push_str(delta),
            _ => {}
        }
    }

    fn apply_terminal_response(&mut self, value: &Value) {
        let response = value.get("response").unwrap_or(value);
        copy_non_empty_str(&mut self.model, response, "model");
        self.finish = openai_finish_reason(response);
        if let Some(usage) = response.get("usage").filter(|v| v.is_object()) {
            self.usage = parse_openai_usage(usage);
        }
        let (fb_text, fb_refusal) = extract_openai_output_fallback(response);
        fill_if_empty(&mut self.text, fb_text);
        fill_if_empty(&mut self.refusal, fb_refusal);
    }

    fn apply_event(
        &mut self,
        ev: SseEvent,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        let trimmed = ev.data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Ok(());
        }
        let value = parse_sse_json(Provider::OpenAi, trimmed)?;
        let kind = ev
            .event
            .as_deref()
            .or_else(|| value.get("type").and_then(Value::as_str))
            .unwrap_or("");
        match kind {
            "response.completed" | "response.incomplete" => {
                self.apply_terminal_response(&value);
                Ok(())
            }
            "response.failed" | "error" => {
                let target = value.get("response").unwrap_or(&value);
                let msg = extract_nested_error(target)
                    .or_else(|| extract_nested_error(&value))
                    .unwrap_or_else(|| "Die OpenAI-Antwort ist fehlgeschlagen.".to_string());
                Err(make_provider_error(Provider::OpenAi, msg))
            }
            other => {
                self.apply_delta_event(other, &value, events);
                Ok(())
            }
        }
    }

    fn into_row(self, prompt: String, secs: Option<u64>) -> JobRow {
        let finish = default_finish_reason(self.finish);
        let error = if !self.refusal.trim().is_empty() && self.text.is_empty() {
            Some(json!(format!(
                "Das Modell hat abgelehnt: {}",
                self.refusal.trim()
            )))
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
            usage: self.usage,
            error,
            secs,
            files: Vec::new(),
            replay_steps: Vec::new(),
        }
    }
}

#[async_trait]
impl LiveChatProvider for OpenAiLiveChatProvider {
    fn provider(&self) -> Provider {
        Provider::OpenAi
    }

    async fn upload_file(
        &self,
        filename: &str,
        bytes: &[u8],
        _mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        let problems = validate_files_for_provider(Provider::OpenAi, &[filename.to_string()]);
        if !problems.is_empty() {
            return Err(CoreError::Validation(problems.join("\n")));
        }
        let (kind, canonical_mime) = classify_file(filename)?;
        let cache = SharedCacheRef(Arc::clone(&self.cache));
        let req = FileUploadRequest {
            provider: Provider::OpenAi,
            original_name: filename,
            mime_type: canonical_mime,
            bytes,
            min_remaining_ttl: SignedDuration::ZERO,
        };
        get_or_upload_file(
            &cache,
            req,
            Timestamp::now(),
            |cached| {
                let id = cached.remote_file_id.clone();
                async move { self.verify_remote_file(&id).await }
            },
            || self.upload_remote_file(filename, bytes, canonical_mime, kind),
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
        let url = format!("{}/v1/responses", self.base_url);
        let body = build_openai_stream_body(&request);
        let auth = self.auth_header()?;

        let response = self
            .streaming_client
            .post(&url)
            .header(AUTHORIZATION, auth)
            .header(ACCEPT, "text/event-stream")
            .json(&body)
            .send()
            .await
            .map_err(|err| {
                emit_stream_failed(
                    &events,
                    Provider::OpenAi,
                    format_reqwest_error(Provider::OpenAi, &err),
                )
            })?;

        let mut acc = OpenAiStreamAcc::new(&request.model);
        let result = consume_sse_response(Provider::OpenAi, response, |ev| {
            acc.apply_event(ev, &events)
        })
        .await;

        if let Err(err) = result {
            return Err(emit_stream_failed(&events, Provider::OpenAi, err));
        }

        let row = acc.into_row(prompt, elapsed_secs(started));
        let _ = events.send(LiveChatStreamEvent::Completed { row: Box::new(row) });
        Ok(())
    }
}
