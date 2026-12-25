//! Live-/Streaming-Chat über SSE für Gemini, OpenAI und Claude (Meilenstein M4).

pub mod claude;
pub(crate) mod claude_stream;
pub mod gemini;
pub mod openai;
pub mod runner;
pub mod seed;
pub mod sse;

use std::path::PathBuf;
use std::sync::Arc;

use reqwest::header::HeaderValue;
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

use crate::CoreError;
use crate::file_cache::FileCacheStore;
use crate::jobs::factory::{JobNamer, create_gemini_namer, missing_key_message};
use crate::live_chat::claude::ClaudeLiveChatProvider;
use crate::live_chat::gemini::GeminiLiveChatProvider;
use crate::live_chat::openai::OpenAiLiveChatProvider;
use crate::logging::mask_secrets;
use crate::provider::{
    LiveChatProvider, LiveChatRequest, LiveChatRole, LiveChatStreamEvent, Provider,
};
use crate::secrets::SecretStore;

pub use claude::{
    ANTHROPIC_API_VERSION, CLAUDE_CACHE_TTL, CLAUDE_CODE_EXECUTION_TOOL_TYPE,
    CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS, ClaudeLiveChatConfig, DEFAULT_CLAUDE_BASE_URL,
};
pub use gemini::GeminiLiveChatProvider as GeminiStreamProvider;
pub use openai::{DEFAULT_OPENAI_BASE_URL, OpenAiLiveChatConfig};
pub use runner::{
    LiveChatEvent, LiveChatEventSink, LiveChatRunner, LiveChatTurnTask, NoopLiveChatEventSink,
    RetryLiveChatRequest, SendLiveChatRequest, StartedLiveChatTurn,
};
pub use seed::{LiveChatSeed, LiveChatSeedTurn, live_chat_seed_from_job};
pub use sse::{SseEvent, SseParser, consume_sse_response};

const MAX_ERROR_BODY_CHARS: usize = 300;

/// Schnittstelle zum Erzeugen konkreter [`LiveChatProvider`]-Instanzen (austauschbar in Tests).
pub trait LiveChatProviderFactory: Send + Sync {
    fn create_live_chat(&self, provider: Provider) -> Result<Arc<dyn LiveChatProvider>, CoreError>;

    /// Liefert optional einen Namensgenerator (`Ok(None)`, falls kein Gemini-API-Key hinterlegt ist).
    fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
        Ok(None)
    }
}

/// Produktive Factory für Live-Chat-Provider auf Basis von [`SecretStore`] und [`FileCacheStore`].
pub struct DefaultLiveChatProviderFactory<S: SecretStore> {
    secrets: S,
    cache: Arc<dyn FileCacheStore>,
    data_dir: PathBuf,
}

impl<S: SecretStore> DefaultLiveChatProviderFactory<S> {
    pub fn new(secrets: S, cache: Arc<dyn FileCacheStore>, data_dir: PathBuf) -> Self {
        Self {
            secrets,
            cache,
            data_dir,
        }
    }

    fn require_key(&self, provider: Provider) -> Result<String, CoreError> {
        let Some((key, _source)) = self.secrets.get_api_key(provider)? else {
            return Err(CoreError::Validation(missing_key_message(provider)));
        };
        if key.trim().is_empty() {
            return Err(CoreError::Validation(missing_key_message(provider)));
        }
        Ok(key)
    }
}

impl<S: SecretStore> LiveChatProviderFactory for DefaultLiveChatProviderFactory<S> {
    fn create_live_chat(&self, provider: Provider) -> Result<Arc<dyn LiveChatProvider>, CoreError> {
        let api_key = self.require_key(provider)?;
        let cache = Arc::clone(&self.cache);
        match provider {
            Provider::Gemini => Ok(Arc::new(GeminiLiveChatProvider::new(
                api_key,
                cache,
                self.data_dir.clone(),
            )?)),
            Provider::OpenAi => Ok(Arc::new(OpenAiLiveChatProvider::new(api_key, cache)?)),
            Provider::Claude => Ok(Arc::new(ClaudeLiveChatProvider::new(
                api_key,
                cache,
                self.data_dir.clone(),
            )?)),
        }
    }

    fn create_namer(&self) -> Result<Option<Arc<dyn JobNamer>>, CoreError> {
        create_gemini_namer(&self.secrets, &self.cache, &self.data_dir)
    }
}

pub(crate) fn custom_effort(effort: Option<&str>) -> Option<&str> {
    effort
        .map(str::trim)
        .filter(|val| !val.is_empty() && !val.eq_ignore_ascii_case("Standard"))
}

pub(crate) fn sensitive_header(value: &str, provider: Provider) -> Result<HeaderValue, CoreError> {
    let mut header = HeaderValue::from_str(value).map_err(|_| CoreError::Provider {
        provider: provider.display_name().to_string(),
        message: "Der API-Key enthält ungültige Header-Zeichen.".to_string(),
    })?;
    header.set_sensitive(true);
    Ok(header)
}

pub(crate) fn extract_nested_error(value: &Value) -> Option<String> {
    let err = value.get("error").unwrap_or(value);
    if let Some(text) = err.as_str().filter(|s| !s.trim().is_empty()) {
        return Some(mask_secrets(text));
    }
    let obj = err.as_object()?;
    let msg = obj
        .get("message")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    let kind = obj
        .get("type")
        .or_else(|| obj.get("code"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    match (kind, msg) {
        (Some(k), Some(m)) => Some(mask_secrets(&format!("{k}: {m}"))),
        (None, Some(m)) => Some(mask_secrets(m)),
        (Some(k), None) => Some(mask_secrets(k)),
        (None, None) => None,
    }
}

pub(crate) fn extract_api_error_message(body: &str) -> String {
    if let Ok(parsed) = serde_json::from_str::<Value>(body)
        && let Some(msg) = extract_nested_error(&parsed)
    {
        return msg;
    }
    let snippet: String = body.trim().chars().take(MAX_ERROR_BODY_CHARS).collect();
    if snippet.is_empty() {
        "Leere Fehlerantwort vom Server.".to_string()
    } else {
        mask_secrets(&snippet)
    }
}

pub(crate) fn validate_live_request(request: &LiveChatRequest) -> Result<(), CoreError> {
    if request.model.trim().is_empty() {
        return Err(CoreError::Validation(
            "Bitte zuerst ein Modell auswählen.".to_string(),
        ));
    }
    if request.max_output_tokens == 0 {
        return Err(CoreError::Validation(
            "max_output_tokens muss größer als 0 sein.".to_string(),
        ));
    }
    let has_user = request
        .messages
        .iter()
        .any(|m| m.role == LiveChatRole::User && !m.text.trim().is_empty());
    if !has_user {
        return Err(CoreError::Validation(
            "Es fehlt noch eine Nachricht für den Live-Chat.".to_string(),
        ));
    }
    Ok(())
}

pub(crate) fn last_user_prompt(request: &LiveChatRequest) -> String {
    request
        .messages
        .iter()
        .rev()
        .find(|m| m.role == LiveChatRole::User)
        .map(|m| m.text.clone())
        .unwrap_or_default()
}

pub(crate) fn emit_stream_failed(
    events: &UnboundedSender<LiveChatStreamEvent>,
    provider: Provider,
    err: CoreError,
) -> CoreError {
    let message = mask_secrets(&err.to_string());
    let _ = events.send(LiveChatStreamEvent::Failed { message });
    let _ = provider;
    err
}

pub(crate) fn parse_sse_json(provider: Provider, data: &str) -> Result<Value, CoreError> {
    serde_json::from_str::<Value>(data).map_err(|err| CoreError::Provider {
        provider: provider.display_name().to_string(),
        message: format!("Ungültiges JSON im SSE-Stream: {err}"),
    })
}

pub(crate) fn non_empty_string(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

pub(crate) fn elapsed_secs(started: std::time::Instant) -> Option<u64> {
    Some(started.elapsed().as_secs())
}

pub(crate) fn make_provider_error(provider: Provider, message: impl Into<String>) -> CoreError {
    CoreError::Provider {
        provider: provider.display_name().to_string(),
        message: mask_secrets(&message.into()),
    }
}

pub(crate) fn non_empty_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub(crate) fn map_messages_with_files<F>(request: &LiveChatRequest, mut build: F) -> Vec<Value>
where
    F: FnMut(&crate::provider::LiveChatMessage, Option<&[crate::provider::UploadedFile]>) -> Value,
{
    let mut attached = false;
    request
        .messages
        .iter()
        .map(|msg| {
            let files = (!attached && msg.role == LiveChatRole::User && !request.files.is_empty())
                .then(|| {
                    attached = true;
                    request.files.as_slice()
                });
            build(msg, files)
        })
        .collect()
}

pub(crate) fn push_thinking_chunk(
    buf: &mut String,
    chunk: &str,
    events: &UnboundedSender<LiveChatStreamEvent>,
) {
    if chunk.is_empty() {
        return;
    }
    buf.push_str(chunk);
    let _ = events.send(LiveChatStreamEvent::ThinkingDelta {
        text: chunk.to_string(),
    });
}

pub(crate) fn artifact_scope(request: &LiveChatRequest) -> (&str, &str) {
    let entry = request
        .artifact_entry
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("live");
    let row_key = request
        .artifact_row_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("prompt-1");
    (entry, row_key)
}

pub(crate) fn push_text_chunk(
    buf: &mut String,
    chunk: &str,
    events: &UnboundedSender<LiveChatStreamEvent>,
) {
    if chunk.is_empty() {
        return;
    }
    buf.push_str(chunk);
    let _ = events.send(LiveChatStreamEvent::TextDelta {
        text: chunk.to_string(),
    });
}

pub(crate) fn push_text_with_sep(
    buf: &mut String,
    pending_sep: &mut bool,
    chunk: &str,
    events: &UnboundedSender<LiveChatStreamEvent>,
) {
    if chunk.is_empty() {
        return;
    }
    let needs_sep = *pending_sep && !buf.is_empty();
    *pending_sep = false;
    if needs_sep {
        let joined = format!("\n\n{chunk}");
        push_text_chunk(buf, &joined, events);
    } else {
        push_text_chunk(buf, chunk, events);
    }
}

pub(crate) fn copy_non_empty_str(target: &mut String, source: &Value, key: &str) {
    if let Some(val) = non_empty_str(source, key) {
        *target = val.to_string();
    }
}

pub(crate) fn default_finish_reason(finish: String) -> String {
    if finish.is_empty() {
        "STOP".to_string()
    } else {
        finish
    }
}

pub(crate) async fn ensure_http_ok(
    provider: Provider,
    resp: reqwest::Response,
) -> Result<reqwest::Response, CoreError> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp);
    }
    let body = resp.text().await.unwrap_or_default();
    Err(make_provider_error(
        provider,
        format!(
            "HTTP {}: {}",
            status.as_u16(),
            extract_api_error_message(&body)
        ),
    ))
}

pub(crate) async fn ensure_upload_ok(
    provider: Provider,
    resp: reqwest::Response,
) -> Result<String, CoreError> {
    Ok(ensure_http_ok(provider, resp)
        .await?
        .text()
        .await
        .unwrap_or_default())
}

pub(crate) fn require_upload_id(
    provider: Provider,
    body: &str,
) -> Result<(Value, String), CoreError> {
    let val: Value = serde_json::from_str(body)
        .map_err(|err| make_provider_error(provider, format!("Ungültiges JSON: {err}")))?;
    let id = non_empty_str(&val, "id")
        .ok_or_else(|| make_provider_error(provider, "Files-API-Antwort enthält keine ID."))?
        .to_string();
    Ok((val, id))
}
