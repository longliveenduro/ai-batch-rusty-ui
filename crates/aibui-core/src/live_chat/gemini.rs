//! Google-Gemini-Implementierung von [`LiveChatProvider`] (`:streamGenerateContent?alt=sse`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use reqwest::Client;
use reqwest::header::ACCEPT;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::CoreError;
use crate::file_cache::FileCacheStore;
use crate::gemini::images::{extract_batch_images, save_gemini_images};
use crate::gemini::parser::parse_batch_usage;
use crate::gemini::transport::{DEFAULT_GEMINI_BASE_URL, file_uri_for, normalize_model_resource};
use crate::gemini::{GeminiConfig, GeminiProvider, cache_control_off_entry};
use crate::http::{HttpClientConfig, build_http_client, format_reqwest_error};
use crate::live_chat::sse::consume_sse_response;
use crate::live_chat::{
    artifact_scope, copy_non_empty_str, custom_effort, default_finish_reason, elapsed_secs,
    emit_stream_failed, extract_nested_error, last_user_prompt, make_provider_error,
    map_messages_with_files, non_empty_str, non_empty_string, parse_sse_json, push_text_with_sep,
    push_thinking_chunk, sensitive_header, validate_live_request,
};
use crate::provider::{
    BatchProvider, LiveChatMessage, LiveChatProvider, LiveChatRequest, LiveChatRole,
    LiveChatStreamEvent, Provider, UploadedFile,
};
use crate::records::{JobRow, RowFile, TokenUsage};

const API_KEY_HEADER: &str = "x-goog-api-key";
const DEFAULT_MIME_TYPE: &str = "application/pdf";

/// Streaming-Chat-Client für Google Gemini (wiederverwendet Files API & SHA-256-Cache).
pub struct GeminiLiveChatProvider {
    uploader: GeminiProvider,
    client: Client,
    base_url: String,
    api_key: String,
}

impl GeminiLiveChatProvider {
    pub fn new(
        api_key: impl Into<String>,
        cache: Arc<dyn FileCacheStore>,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, CoreError> {
        Self::with_config(
            api_key,
            GeminiConfig::default(),
            HttpClientConfig::streaming(),
            cache,
            data_dir,
        )
    }

    pub fn with_config(
        api_key: impl Into<String>,
        config: GeminiConfig,
        streaming_http: HttpClientConfig,
        cache: Arc<dyn FileCacheStore>,
        data_dir: impl Into<PathBuf>,
    ) -> Result<Self, CoreError> {
        let key = api_key.into();
        let base_url = config.base_url.trim_end_matches('/').to_string();
        let uploader = GeminiProvider::with_config(key.clone(), config, cache, data_dir)?;
        let client = build_http_client(&streaming_http)?;
        Ok(Self {
            uploader,
            client,
            base_url,
            api_key: key,
        })
    }

    /// Erzeugt einen Provider mit austauschbarem `GeminiProvider`-Uploader (für Tests).
    pub fn with_uploader(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        streaming_http: &HttpClientConfig,
        uploader: GeminiProvider,
    ) -> Result<Self, CoreError> {
        let client = build_http_client(streaming_http)?;
        Ok(Self {
            uploader,
            client,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
        })
    }
}

fn gemini_file_part(file: &UploadedFile, base_url: &str) -> Value {
    let mime = if file.mime_type.trim().is_empty() {
        DEFAULT_MIME_TYPE
    } else {
        file.mime_type.as_str()
    };
    json!({
        "file_data": {
            "mime_type": mime,
            "file_uri": file_uri_for(base_url, &file.id),
        }
    })
}

fn build_content_entry(
    msg: &LiveChatMessage,
    files: Option<&[UploadedFile]>,
    base_url: &str,
) -> Value {
    let role = match msg.role {
        LiveChatRole::User => "user",
        LiveChatRole::Assistant => "model",
    };
    let mut parts: Vec<Value> = files
        .unwrap_or(&[])
        .iter()
        .map(|f| gemini_file_part(f, base_url))
        .collect();
    parts.push(json!({ "text": msg.text }));
    json!({ "role": role, "parts": parts })
}

pub(crate) fn build_gemini_stream_body(request: &LiveChatRequest, base_url: &str) -> Value {
    let contents = map_messages_with_files(request, |msg, files| {
        build_content_entry(msg, files, base_url)
    });

    let mut thinking_config = serde_json::Map::new();
    thinking_config.insert("include_thoughts".to_string(), json!(true));
    if let Some(level) = custom_effort(request.thinking_effort.as_deref()) {
        thinking_config.insert("thinking_level".to_string(), json!(level));
    }

    let mut body = serde_json::Map::new();
    if !request.system.trim().is_empty() {
        body.insert(
            "system_instruction".to_string(),
            json!({ "parts": [{ "text": request.system }] }),
        );
    }
    body.insert("contents".to_string(), Value::Array(contents));
    body.insert(
        "generation_config".to_string(),
        json!({
            "max_output_tokens": request.max_output_tokens,
            "thinking_config": Value::Object(thinking_config),
        }),
    );
    if request.enable_code_execution {
        body.insert("tools".to_string(), json!([{ "code_execution": {} }]));
    }
    body.extend(cache_control_off_entry(
        request.enable_prompt_cache,
        &request.model,
        "OFF",
    ));
    Value::Object(body)
}

struct GeminiStreamAcc {
    text: String,
    thinking: String,
    pending_text_sep: bool,
    images: Vec<(String, String)>,
    model: String,
    finish: String,
    usage: TokenUsage,
}

impl GeminiStreamAcc {
    fn new(default_model: &str) -> Self {
        Self {
            text: String::new(),
            thinking: String::new(),
            pending_text_sep: false,
            images: Vec::new(),
            model: default_model.to_string(),
            finish: String::new(),
            usage: TokenUsage::default(),
        }
    }

    fn apply_part(&mut self, part: &Value, events: &UnboundedSender<LiveChatStreamEvent>) {
        let is_thought = part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(chunk) = non_empty_str(part, "text") {
            if is_thought {
                push_thinking_chunk(&mut self.thinking, chunk, events);
            } else {
                push_text_with_sep(&mut self.text, &mut self.pending_text_sep, chunk, events);
            }
        } else if !is_thought && !self.text.is_empty() {
            self.pending_text_sep = true;
        }
    }

    fn apply_chunk(
        &mut self,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        if let Some(err_msg) = value.get("error").and_then(|_| extract_nested_error(value)) {
            return Err(make_provider_error(Provider::Gemini, err_msg));
        }
        copy_non_empty_str(&mut self.model, value, "modelVersion");
        copy_non_empty_str(&mut self.model, value, "model_version");
        if let Some(usage_val) = value
            .get("usageMetadata")
            .or_else(|| value.get("usage_metadata"))
            .filter(|v| v.is_object())
        {
            self.usage = parse_batch_usage(usage_val);
        }
        self.apply_candidate(value, events);
        Ok(())
    }

    fn apply_candidate(&mut self, value: &Value, events: &UnboundedSender<LiveChatStreamEvent>) {
        let Some(candidate) = value
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
        else {
            return;
        };
        if let Some(parts) = candidate
            .get("content")
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                self.apply_part(part, events);
            }
            self.images.extend(extract_batch_images(parts));
        }
        copy_non_empty_str(&mut self.finish, candidate, "finishReason");
        copy_non_empty_str(&mut self.finish, candidate, "finish_reason");
    }

    fn into_row(self, prompt: String, secs: Option<u64>, files: Vec<RowFile>) -> JobRow {
        let finish = default_finish_reason(self.finish);
        let error = (self.text.is_empty() && files.is_empty())
            .then(|| json!(format!("Keine Antwort (finishReason: {finish})")));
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
            files,
        }
    }
}

#[async_trait]
impl LiveChatProvider for GeminiLiveChatProvider {
    fn provider(&self) -> Provider {
        Provider::Gemini
    }

    async fn upload_file(
        &self,
        filename: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<UploadedFile, CoreError> {
        self.uploader.upload_file(filename, bytes, mime_type).await
    }

    async fn send_message_stream(
        &self,
        request: LiveChatRequest,
        events: UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        validate_live_request(&request)?;
        let started = Instant::now();
        let prompt = last_user_prompt(&request);
        let model_res = normalize_model_resource(&request.model);
        let base = if self.base_url.is_empty() {
            DEFAULT_GEMINI_BASE_URL
        } else {
            self.base_url.as_str()
        };
        let url = format!("{base}/v1beta/{model_res}:streamGenerateContent?alt=sse");
        let body = build_gemini_stream_body(&request, base);
        let header = sensitive_header(&self.api_key, Provider::Gemini)?;

        let response = self
            .client
            .post(&url)
            .header(API_KEY_HEADER, header)
            .header(ACCEPT, "text/event-stream")
            .json(&body)
            .send()
            .await
            .map_err(|err| {
                emit_stream_failed(
                    &events,
                    Provider::Gemini,
                    format_reqwest_error(Provider::Gemini, &err),
                )
            })?;

        let mut acc = GeminiStreamAcc::new(&request.model);
        let result = consume_sse_response(Provider::Gemini, response, |ev| {
            let trimmed = ev.data.trim();
            if trimmed.is_empty() || trimmed == "[DONE]" {
                return Ok(());
            }
            let parsed = parse_sse_json(Provider::Gemini, trimmed)?;
            acc.apply_chunk(&parsed, &events)
        })
        .await;

        if let Err(err) = result {
            return Err(emit_stream_failed(&events, Provider::Gemini, err));
        }

        let (entry_name, row_key) = artifact_scope(&request);
        let files = save_gemini_images(self.uploader.artifacts(), entry_name, row_key, &acc.images);
        let row = acc.into_row(prompt, elapsed_secs(started), files);
        let _ = events.send(LiveChatStreamEvent::Completed { row: Box::new(row) });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_live_request(model: &str, enable_prompt_cache: bool) -> LiveChatRequest {
        LiveChatRequest {
            model: model.to_string(),
            system: "Sei präzise.".to_string(),
            files: Vec::new(),
            messages: vec![LiveChatMessage {
                role: LiveChatRole::User,
                text: "Hallo".to_string(),
            }],
            thinking_effort: Some("high".to_string()),
            max_output_tokens: 4096,
            enable_prompt_cache,
            enable_code_execution: false,
            artifact_entry: None,
            artifact_row_key: None,
            container_id: None,
        }
    }

    #[test]
    fn stream_body_sets_cache_control_off_only_when_disabled_on_gemini_4() {
        let off = build_gemini_stream_body(
            &sample_live_request("gemini-4-carbon", false),
            "https://example.test",
        );
        assert_eq!(off["cache_control"], json!({ "mode": "OFF" }));

        let on = build_gemini_stream_body(
            &sample_live_request("gemini-4-carbon", true),
            "https://example.test",
        );
        assert!(on.get("cache_control").is_none());

        let legacy = build_gemini_stream_body(
            &sample_live_request("gemini-3.8-flash", false),
            "https://example.test",
        );
        assert!(legacy.get("cache_control").is_none());
    }
}
