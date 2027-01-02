//! Google-Gemini-Implementierung von [`LiveChatProvider`] über die Interactions API
//! (`POST /v1beta/interactions` mit `stream: true`).
//!
//! Mehrrunden-Chats laufen zustandslos (`store: false`): Jede Runde sendet den ganzen
//! Verlauf als `steps` samt der unveränderten `thought`-/`signature`-Blöcke früherer
//! Antworten. So bleibt nichts serverseitig gespeichert, und Chats lassen sich
//! unabhängig von Googles Aufbewahrungsfristen fortsetzen. `previous_interaction_id`
//! setzt `store: true` voraus und wird deshalb nicht verwendet.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use reqwest::Client;
use reqwest::header::ACCEPT;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::CoreError;
use crate::artifacts::ArtifactStore;
use crate::file_cache::FileCacheStore;
use crate::gemini::background::input_part;
use crate::gemini::parser::parse_interaction;
use crate::gemini::transport::DEFAULT_GEMINI_BASE_URL;
use crate::gemini::{GeminiConfig, GeminiProvider, cache_control_off_entry};
use crate::http::{HttpClientConfig, build_http_client, format_reqwest_error};
use crate::live_chat::sse::{SseEvent, consume_sse_response};
use crate::live_chat::{
    artifact_scope, copy_non_empty_str, custom_effort, elapsed_secs, emit_stream_failed,
    extract_nested_error, last_user_prompt, make_provider_error, map_messages_with_files,
    non_empty_str, non_empty_string, parse_sse_json, push_text_with_sep, push_thinking_chunk,
    sensitive_header, validate_live_request,
};
use crate::provider::{
    BatchProvider, LiveChatMessage, LiveChatProvider, LiveChatRequest, LiveChatRole,
    LiveChatStreamEvent, Provider, UploadedFile,
};
use crate::records::JobRow;

const API_KEY_HEADER: &str = "x-goog-api-key";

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

fn user_input_step(msg: &LiveChatMessage, files: &[UploadedFile], base_url: &str) -> Value {
    let mut content: Vec<Value> = files
        .iter()
        .map(|file| input_part(file, base_url))
        .collect();
    content.push(json!({ "type": "text", "text": msg.text }));
    json!({ "type": "user_input", "content": content })
}

/// Gespeicherte Antwortschritte unverändert, sonst die Antwort als reiner Text.
fn model_steps(msg: &LiveChatMessage) -> Vec<Value> {
    if msg.replay_steps.is_empty() {
        vec![json!({
            "type": "model_output",
            "content": [{ "type": "text", "text": msg.text }],
        })]
    } else {
        msg.replay_steps.clone()
    }
}

/// Schritte einer Verlaufsnachricht im Interactions-Format.
fn history_steps(
    msg: &LiveChatMessage,
    files: Option<&[UploadedFile]>,
    base_url: &str,
) -> Vec<Value> {
    match msg.role {
        LiveChatRole::User => vec![user_input_step(msg, files.unwrap_or_default(), base_url)],
        LiveChatRole::Assistant => model_steps(msg),
    }
}

fn generation_config(request: &LiveChatRequest) -> Value {
    let mut config = json!({
        "max_output_tokens": request.max_output_tokens,
        "thinking_summaries": "auto",
    });
    if let Some(level) = custom_effort(request.thinking_effort.as_deref()) {
        config["thinking_level"] = json!(level);
    }
    config
}

/// Baut den Body für `POST /v1beta/interactions` (zustandslos, Streaming).
///
/// `model`, `system_instruction`, `tools`, `generation_config` und `cache_control` hängen nur
/// von der Sitzungskonfiguration ab und bleiben so über alle Runden gleich (Cache-Präfix).
pub(crate) fn build_gemini_interaction_body(request: &LiveChatRequest, base_url: &str) -> Value {
    let input = map_messages_with_files(request, |msg, files| history_steps(msg, files, base_url));
    let mut body = Map::new();
    body.insert("model".to_string(), json!(request.model));
    body.insert("store".to_string(), json!(false));
    body.insert("stream".to_string(), json!(true));
    if !request.system.trim().is_empty() {
        body.insert("system_instruction".to_string(), json!(request.system));
    }
    if request.enable_code_execution {
        body.insert("tools".to_string(), json!([{ "type": "code_execution" }]));
    }
    body.insert("generation_config".to_string(), generation_config(request));
    body.extend(cache_control_off_entry(
        request.enable_prompt_cache,
        &request.model,
    ));
    body.insert("input".to_string(), Value::Array(input.concat()));
    Value::Object(body)
}

fn step_kind(value: &Value) -> &str {
    value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn step_index(value: &Value) -> u64 {
    value.get("index").and_then(Value::as_u64).unwrap_or(0)
}

fn text_of(value: &Value) -> &str {
    value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Hängt einen Inhaltsblock an `step[key]` an; aufeinanderfolgende Textfragmente
/// werden wie in der nicht gestreamten Antwort zu einem Block verbunden.
fn append_content(step: &mut Value, key: &str, block: &Value) {
    let Some(obj) = step.as_object_mut() else {
        return;
    };
    let Some(items) = obj.entry(key).or_insert_with(|| json!([])).as_array_mut() else {
        return;
    };
    let last_text = items
        .last_mut()
        .filter(|last| step_kind(last) == "text" && step_kind(block) == "text");
    if let Some(last) = last_text {
        let joined = format!("{}{}", text_of(last), text_of(block));
        last["text"] = json!(joined);
    } else {
        items.push(block.clone());
    }
}

/// Übernimmt Werkzeug-Deltas (`arguments`, `result`, `signature`) in den gleichartigen Schritt.
fn merge_tool_delta(step: &mut Value, delta: &Value) {
    if step_kind(step) != step_kind(delta) {
        return;
    }
    if let (Some(target), Some(source)) = (step.as_object_mut(), delta.as_object()) {
        target.extend(source.clone());
    }
}

/// Schritte für die Wiederholung in Folgerunden – nur nach regulärem Abschluss und ohne
/// Base64-Daten (Bilder liegen als Artefakt vor und dürfen nicht in SQLite landen).
fn replayable_steps(finish: &str, steps: Vec<Value>) -> Vec<Value> {
    if finish != "STOP" {
        return Vec::new();
    }
    // Die Eingabe sendet jede Runde selbst; ein zurückgemeldetes `user_input` entfällt.
    steps
        .into_iter()
        .filter(|step| step_kind(step) != "user_input")
        .filter_map(replayable_step)
        .collect()
}

fn replayable_step(mut step: Value) -> Option<Value> {
    for key in ["content", "result", "summary"] {
        if let Some(items) = step.get_mut(key).and_then(Value::as_array_mut) {
            items.retain(|item| item.get("data").is_none());
        }
    }
    let keep = match step_kind(&step) {
        "model_output" => step["content"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "thought" => non_empty_str(&step, "signature").is_some(),
        _ => true,
    };
    keep.then_some(step)
}

/// Setzt aus den SSE-Ereignissen einer Interaktion wieder deren `steps` zusammen.
struct GeminiStreamAcc {
    model: String,
    status: String,
    usage: Value,
    steps: BTreeMap<u64, Value>,
    text: String,
    thinking: String,
    pending_text_sep: bool,
}

impl GeminiStreamAcc {
    fn new(default_model: &str) -> Self {
        Self {
            model: default_model.to_string(),
            status: String::new(),
            usage: Value::Null,
            steps: BTreeMap::new(),
            text: String::new(),
            thinking: String::new(),
            pending_text_sep: false,
        }
    }

    fn apply_sse(
        &mut self,
        sse: &SseEvent,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        let data = sse.data.trim();
        if matches!(data, "" | "[DONE]") {
            return Ok(());
        }
        let value = parse_sse_json(Provider::Gemini, data)?;
        let kind = non_empty_str(&value, "event_type")
            .or(sse.event.as_deref())
            .unwrap_or_default();
        self.apply_event(kind, &value, events)
    }

    fn apply_event(
        &mut self,
        kind: &str,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        match kind {
            "step.start" => self.start_step(value),
            "step.delta" => self.apply_delta(step_index(value), &value["delta"], events),
            "interaction.created" | "interaction.status_update" | "interaction.completed" => {
                self.apply_interaction(value.get("interaction").unwrap_or(value));
            }
            "error" => {
                let message = extract_nested_error(value)
                    .unwrap_or_else(|| "Unbekannter Stream-Fehler".to_string());
                return Err(make_provider_error(Provider::Gemini, message));
            }
            _ => {}
        }
        Ok(())
    }

    fn apply_interaction(&mut self, interaction: &Value) {
        copy_non_empty_str(&mut self.model, interaction, "model");
        copy_non_empty_str(&mut self.status, interaction, "status");
        if let Some(usage) = interaction.get("usage").filter(|v| v.is_object()) {
            self.usage = usage.clone();
        }
    }

    /// Legt den Schritt an; Inhalte folgen als `step.delta`.
    fn start_step(&mut self, value: &Value) {
        let step = value["step"].clone();
        self.pending_text_sep |= step_kind(&step).starts_with("code_execution");
        self.steps.insert(step_index(value), step);
    }

    fn apply_delta(
        &mut self,
        index: u64,
        delta: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let step = self
            .steps
            .entry(index)
            .or_insert_with(|| json!({ "type": "model_output" }));
        match step_kind(delta) {
            kind @ ("text" | "image") => {
                let chunk = text_of(delta);
                push_text_with_sep(&mut self.text, &mut self.pending_text_sep, chunk, events);
                self.pending_text_sep |= kind == "image";
                append_content(step, "content", delta);
            }
            "thought_summary" => {
                let block = &delta["content"];
                push_thinking_chunk(&mut self.thinking, text_of(block), events);
                append_content(step, "summary", block);
            }
            "thought_signature" => step["signature"] = delta["signature"].clone(),
            _ => merge_tool_delta(step, delta),
        }
    }

    /// Ein Stream ohne abschließenden Status gilt als abgebrochen.
    fn ensure_finished(&self) -> Result<(), CoreError> {
        if matches!(self.status.as_str(), "" | "in_progress" | "queued") {
            return Err(make_provider_error(
                Provider::Gemini,
                "Der Stream endete vor Abschluss der Interaktion.",
            ));
        }
        Ok(())
    }

    /// Wertet die Runde wie eine Hintergrund-Interaktion aus (Text, Usage, Bilder, Fehler).
    fn into_row(self, request: &LiveChatRequest, artifacts: &ArtifactStore) -> JobRow {
        let (entry_name, row_key) = artifact_scope(request);
        let prompts = BTreeMap::from([(row_key.to_string(), last_user_prompt(request))]);
        let steps: Vec<Value> = self.steps.into_values().collect();
        let interaction = json!({
            "status": self.status,
            "model": self.model,
            "steps": steps,
            "usage": self.usage,
        });
        let artifacts = Some((artifacts, entry_name));
        let mut row = parse_interaction(&interaction, row_key, &prompts, artifacts);
        row.thinking = non_empty_string(self.thinking);
        row.replay_steps = replayable_steps(&row.finish, steps);
        row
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
        let base = if self.base_url.is_empty() {
            DEFAULT_GEMINI_BASE_URL
        } else {
            self.base_url.as_str()
        };
        let url = format!("{base}/v1beta/interactions");
        let body = build_gemini_interaction_body(&request, base);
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
        let consumed = consume_sse_response(Provider::Gemini, response, |sse| {
            acc.apply_sse(&sse, &events)
        })
        .await;
        if let Err(err) = consumed.and_then(|()| acc.ensure_finished()) {
            return Err(emit_stream_failed(&events, Provider::Gemini, err));
        }

        let mut row = acc.into_row(&request, self.uploader.artifacts());
        row.secs = elapsed_secs(started);
        let _ = events.send(LiveChatStreamEvent::Completed { row: Box::new(row) });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    const BASE: &str = "https://example.test";

    fn message(role: LiveChatRole, text: &str) -> LiveChatMessage {
        LiveChatMessage {
            role,
            text: text.to_string(),
            replay_steps: Vec::new(),
        }
    }

    fn sample_live_request(model: &str, enable_prompt_cache: bool) -> LiveChatRequest {
        LiveChatRequest {
            model: model.to_string(),
            system: "Sei präzise.".to_string(),
            files: vec![UploadedFile {
                id: "files/abc".to_string(),
                original_name: "doc.pdf".to_string(),
                mime_type: "application/pdf".to_string(),
                sha256: "00".to_string(),
            }],
            messages: vec![message(LiveChatRole::User, "Frage 1")],
            thinking_effort: Some("high".to_string()),
            max_output_tokens: 4096,
            enable_prompt_cache,
            enable_code_execution: true,
            artifact_entry: None,
            artifact_row_key: Some("prompt-1".to_string()),
            container_id: None,
        }
    }

    #[test]
    fn body_uses_interactions_format() {
        let body =
            build_gemini_interaction_body(&sample_live_request("gemini-4-carbon", false), BASE);
        assert_eq!(
            body,
            json!({
                "model": "gemini-4-carbon",
                "store": false,
                "stream": true,
                "system_instruction": "Sei präzise.",
                "tools": [{ "type": "code_execution" }],
                "generation_config": {
                    "max_output_tokens": 4096,
                    "thinking_summaries": "auto",
                    "thinking_level": "high",
                },
                "cache_control": { "mode": "off" },
                "input": [{ "type": "user_input", "content": [
                    { "type": "document", "uri": format!("{BASE}/v1beta/files/abc"),
                      "mime_type": "application/pdf" },
                    { "type": "text", "text": "Frage 1" },
                ] }],
            })
        );
    }

    #[test]
    fn follow_up_keeps_config_and_prefix_and_replays_steps_unchanged() {
        let first = sample_live_request("gemini-4-carbon", false);
        let mut body1 = build_gemini_interaction_body(&first, BASE);
        let thought = json!({ "type": "thought", "signature": "c2ln", "summary": [] });
        let output = json!({ "type": "model_output",
            "content": [{ "type": "text", "text": "Antwort 1" }] });
        let mut answer = message(LiveChatRole::Assistant, "Antwort 1");
        answer.replay_steps = vec![thought.clone(), output.clone()];
        let mut second = first;
        second.messages.extend([
            answer,
            message(LiveChatRole::User, "Frage 2"),
            message(LiveChatRole::Assistant, "Abgebrochene Antwort"),
            message(LiveChatRole::User, "Frage 3"),
        ]);
        let mut body2 = build_gemini_interaction_body(&second, BASE);

        let input1 = body1["input"].take();
        let input2 = body2["input"].take();
        assert_eq!(body1, body2, "außer input muss alles stabil bleiben");
        let user = |text: &str| json!({ "type": "user_input", "content": [{ "type": "text", "text": text }] });
        let plain = json!({ "type": "model_output",
            "content": [{ "type": "text", "text": "Abgebrochene Antwort" }] });
        assert_eq!(
            input2,
            json!([
                input1[0],
                thought,
                output,
                user("Frage 2"),
                plain,
                user("Frage 3")
            ])
        );
    }

    #[test]
    fn body_omits_cache_control_when_enabled_or_not_gemini_4() {
        let on = build_gemini_interaction_body(&sample_live_request("gemini-4-carbon", true), BASE);
        assert!(on.get("cache_control").is_none());

        let mut legacy = sample_live_request("gemini-3.8-flash", false);
        legacy.system = "  ".to_string();
        legacy.enable_code_execution = false;
        legacy.thinking_effort = Some("Standard".to_string());
        let body = build_gemini_interaction_body(&legacy, BASE);
        assert!(body.get("cache_control").is_none());
        assert!(body.get("system_instruction").is_none());
        assert!(body.get("tools").is_none());
        assert!(body["generation_config"].get("thinking_level").is_none());
    }

    fn feed(acc: &mut GeminiStreamAcc, events: &[Value]) -> (Result<(), CoreError>, String) {
        let (tx, mut rx) = unbounded_channel();
        let result = events.iter().try_for_each(|data| {
            let sse = SseEvent {
                event: None,
                data: data.to_string(),
            };
            acc.apply_sse(&sse, &tx)
        });
        let mut streamed = String::new();
        while let Ok(event) = rx.try_recv() {
            if let LiveChatStreamEvent::TextDelta { text } = event {
                streamed.push_str(&text);
            }
        }
        (result, streamed)
    }

    fn start(index: u64, step: Value) -> Value {
        json!({ "event_type": "step.start", "index": index, "step": step })
    }

    fn delta(index: u64, delta: Value) -> Value {
        json!({ "event_type": "step.delta", "index": index, "delta": delta })
    }

    fn code_execution_stream() -> Vec<Value> {
        let summary = |t: &str| json!({ "type": "thought_summary", "content": { "type": "text", "text": t } });
        vec![
            json!({ "event_type": "interaction.created", "interaction": {
                "id": "int_1", "status": "in_progress", "model": "gemini-4-carbon-001" } }),
            start(0, json!({ "type": "thought" })),
            delta(0, summary("Ich ")),
            delta(0, summary("rechne.")),
            delta(
                0,
                json!({ "type": "thought_signature", "signature": "c2ln" }),
            ),
            json!({ "event_type": "step.stop", "index": 0 }),
            start(1, json!({ "type": "model_output" })),
            delta(1, json!({ "type": "text", "text": "Code:" })),
            start(
                2,
                json!({ "type": "code_execution_call", "id": "call_1", "signature": "" }),
            ),
            delta(
                2,
                json!({ "type": "code_execution_call", "signature": "Y2FsbA==",
                "arguments": { "language": "python", "code": "print(1)" } }),
            ),
            start(
                3,
                json!({ "type": "code_execution_result", "call_id": "call_1" }),
            ),
            delta(
                3,
                json!({ "type": "code_execution_result", "result": "1\n", "is_error": false }),
            ),
            start(4, json!({ "type": "model_output" })),
            delta(
                4,
                json!({ "type": "image", "mime_type": "image/png", "data": "iVBORw0KGgo=" }),
            ),
            delta(4, json!({ "type": "text", "text": "Fertig" })),
            delta(4, json!({ "type": "text", "text": "." })),
            json!({ "event_type": "interaction.completed", "interaction": {
                "id": "int_1", "status": "completed", "usage": {
                    "total_input_tokens": 100, "total_cached_tokens": 60,
                    "total_output_tokens": 20, "total_thought_tokens": 7,
                    "total_tool_use_tokens": 5 } } }),
        ]
    }

    #[test]
    fn stream_rebuilds_steps_row_and_replay_without_base64() {
        let mut acc = GeminiStreamAcc::new("gemini-4-carbon");
        let (result, streamed) = feed(&mut acc, &code_execution_stream());
        result.unwrap();
        acc.ensure_finished().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let request = sample_live_request("gemini-4-carbon", false);
        let row = acc.into_row(&request, &ArtifactStore::new(dir.path()));

        assert_eq!(streamed, "Code:\n\nFertig.");
        assert_eq!(row.text, streamed);
        assert_eq!(row.prompt, "Frage 1");
        assert_eq!(row.thinking.as_deref(), Some("Ich rechne."));
        assert_eq!(row.model, "gemini-4-carbon-001");
        assert_eq!(row.finish, "STOP");
        assert!(row.error.is_none());
        assert_eq!(
            (row.usage.input, row.usage.cached, row.usage.output),
            (100, 60, 20)
        );
        assert_eq!((row.usage.thinking, row.usage.tool), (7, 5));
        assert_eq!(row.files.len(), 1);
        assert_eq!(
            row.replay_steps,
            vec![
                json!({ "type": "thought", "signature": "c2ln",
                    "summary": [{ "type": "text", "text": "Ich rechne." }] }),
                json!({ "type": "model_output", "content": [{ "type": "text", "text": "Code:" }] }),
                json!({ "type": "code_execution_call", "id": "call_1", "signature": "Y2FsbA==",
                    "arguments": { "language": "python", "code": "print(1)" } }),
                json!({ "type": "code_execution_result", "call_id": "call_1",
                    "result": "1\n", "is_error": false }),
                json!({ "type": "model_output", "content": [{ "type": "text", "text": "Fertig." }] }),
            ]
        );
    }

    #[test]
    fn replay_is_limited_to_regular_stops_and_signed_thoughts() {
        let steps = vec![
            json!({ "type": "user_input", "content": [{ "type": "text", "text": "Frage" }] }),
            json!({ "type": "thought", "summary": [] }),
            json!({ "type": "model_output", "content": [
                { "type": "image", "data": "iVBORw0KGgo=" }] }),
            json!({ "type": "code_execution_result", "call_id": "c", "result": [
                { "type": "image", "data": "iVBORw0KGgo=" },
                { "type": "text", "text": "ok" }] }),
        ];
        assert!(replayable_steps("MAX_TOKENS", steps.clone()).is_empty());
        assert_eq!(
            replayable_steps("STOP", steps),
            vec![json!({ "type": "code_execution_result", "call_id": "c",
                "result": [{ "type": "text", "text": "ok" }] })]
        );
    }

    #[test]
    fn error_events_and_truncated_streams_fail() {
        let mut acc = GeminiStreamAcc::new("gemini-4-carbon");
        let (result, _) = feed(
            &mut acc,
            &[json!({ "event_type": "error",
                "error": { "code": "invalid_request", "message": "Signatur fehlt" } })],
        );
        let message = result.unwrap_err().to_string();
        assert!(
            message.contains("invalid_request: Signatur fehlt"),
            "{message}"
        );

        let mut truncated = GeminiStreamAcc::new("gemini-4-carbon");
        let (result, _) = feed(
            &mut truncated,
            &[json!({ "event_type": "interaction.status_update", "status": "in_progress" })],
        );
        result.unwrap();
        assert!(truncated.ensure_finished().is_err());
    }
}
