//! SSE-Stream-Akkumulator für Anthropic Claude (`/v1/messages`).
//!
//! Sammelt gestreamte Text- und Denk-Deltas, extrahiert `container.id` sowie
//! Dateireferenzen aus Code-Ausführungs-Blöcken, rekonstruiert rohe
//! Assistant-Content-Blöcke für `pause_turn`-Fortsetzungen und summiert
//! Token-Usage über mehrere Segmente hinweg.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value, json};
use tokio::sync::mpsc::UnboundedSender;

use crate::CoreError;
use crate::live_chat::sse::SseEvent;
use crate::live_chat::{
    copy_non_empty_str, default_finish_reason, extract_nested_error, make_provider_error,
    non_empty_str, non_empty_string, parse_sse_json, push_text_with_sep, push_thinking_chunk,
};
use crate::provider::{LiveChatStreamEvent, Provider};
use crate::records::{JobRow, RowFile, TokenUsage};

const TOOL_RESULT_TYPES: &[&str] = &[
    "bash_code_execution_tool_result",
    "code_execution_tool_result",
];

const CODE_EXEC_RESULT_TYPES: &[&str] = &[
    "bash_code_execution_tool_result",
    "code_execution_tool_result",
    "text_editor_code_execution_tool_result",
];

const FINISH_REASON_MAP: &[(&str, &str)] = &[("end_turn", "STOP"), ("max_tokens", "MAX_TOKENS")];

const TEXT_DELTA_FIELDS: &[(&str, &str)] = &[
    ("text_delta", "text"),
    ("thinking_delta", "thinking"),
    ("signature_delta", "signature"),
];

type SseHandler = fn(&mut ClaudeStreamAcc<'_>, &Value, &UnboundedSender<LiveChatStreamEvent>);

const SSE_HANDLERS: &[(&str, SseHandler)] = &[
    ("message_start", |acc, val, ev| {
        acc.apply_message_start(val, ev);
    }),
    ("content_block_start", |acc, val, ev| {
        acc.apply_content_block_start(val, ev);
    }),
    ("content_block_delta", |acc, val, ev| {
        acc.apply_content_delta(val, ev);
    }),
    ("content_block_stop", |acc, val, _| {
        acc.apply_content_block_stop(val);
    }),
    ("message_delta", |acc, val, ev| {
        acc.apply_message_delta(val, ev);
    }),
];

pub(crate) const CONTAINER_EXPIRED_KEYWORDS: &[&str] = &[
    "expir",
    "not found",
    "no longer",
    "invalid",
    "unknown",
    "gone",
    "does not exist",
    "cannot be reused",
    "can't be reused",
    "deleted",
    "terminated",
];

pub(crate) fn extract_container_id(obj: &Value) -> Option<String> {
    obj.get("container")
        .and_then(|c| c.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn error_code_lower(err_obj: &Map<String, Value>) -> String {
    err_obj
        .get("details")
        .and_then(|d| d.get("error_code"))
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn error_message_lower(err_obj: &Map<String, Value>) -> String {
    err_obj
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

fn matches_expired_container_message(status: Option<u16>, err_type: &str, msg: &str) -> bool {
    [
        matches!(status, Some(404 | 410)),
        err_type == "not_found_error",
        CONTAINER_EXPIRED_KEYWORDS.iter().any(|kw| msg.contains(kw)),
    ]
    .into_iter()
    .any(|matched| matched)
}

pub(crate) fn error_indicates_expired_container(
    status: Option<u16>,
    err_obj: &Map<String, Value>,
) -> bool {
    if error_code_lower(err_obj).contains("container") {
        return true;
    }
    let msg = error_message_lower(err_obj);
    let err_type = err_obj.get("type").and_then(Value::as_str).unwrap_or("");
    msg.contains("container") && matches_expired_container_message(status, err_type, &msg)
}

pub(crate) fn is_expired_container_http_error(status: u16, body: &str) -> bool {
    if !matches!(status, 400 | 404 | 410) {
        return false;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    parsed
        .get("error")
        .and_then(Value::as_object)
        .is_some_and(|obj| error_indicates_expired_container(Some(status), obj))
}

fn is_expired_container_sse_error(value: &Value) -> bool {
    value
        .get("error")
        .and_then(Value::as_object)
        .is_some_and(|obj| error_indicates_expired_container(None, obj))
}

fn is_container_unavailable_tool_error(block: &Value) -> bool {
    let is_exec_result = block
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| CODE_EXEC_RESULT_TYPES.contains(&kind));
    let content = block.get("content");
    let is_err_type = content
        .and_then(|c| c.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.ends_with("_error"));
    let is_unavailable = content
        .and_then(|c| c.get("error_code"))
        .and_then(Value::as_str)
        == Some("unavailable");
    [is_exec_result, is_err_type, is_unavailable]
        .into_iter()
        .all(|ok| ok)
}

fn claude_finish_reason(stop_reason: &str) -> String {
    FINISH_REASON_MAP
        .iter()
        .find(|(raw, _)| *raw == stop_reason)
        .map_or_else(
            || stop_reason.to_ascii_uppercase(),
            |(_, mapped)| (*mapped).to_string(),
        )
}

fn merge_usage_object(target: &mut Map<String, Value>, source: &Value) {
    let Some(src) = source.as_object() else {
        return;
    };
    for (k, v) in src {
        if v.is_null() && target.get(k).is_some_and(|existing| !existing.is_null()) {
            continue;
        }
        target.insert(k.clone(), v.clone());
    }
}

fn sum_usage_value(target: &mut Value, source: &Value) {
    if source.is_null() {
        return;
    }
    if let (Some(dst_n), Some(src_n)) = (target.as_u64(), source.as_u64()) {
        *target = json!(dst_n.saturating_add(src_n));
        return;
    }
    if let (Some(dst_map), Some(src_map)) = (target.as_object_mut(), source.as_object()) {
        sum_usage_map(dst_map, src_map);
        return;
    }
    *target = source.clone();
}

fn sum_usage_map(target: &mut Map<String, Value>, source: &Map<String, Value>) {
    for (k, v) in source {
        if let Some(existing) = target.get_mut(k) {
            sum_usage_value(existing, v);
        } else if !v.is_null() {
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

fn build_claude_token_usage(raw_map: Map<String, Value>) -> TokenUsage {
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

fn block_index(value: &Value, fallback: usize) -> usize {
    value
        .get("index")
        .and_then(Value::as_u64)
        .map_or(fallback, |i| i as usize)
}

struct RawContentBlock {
    value: Value,
    partial_json: String,
    has_partial_json: bool,
}

impl RawContentBlock {
    fn new(block: &Value) -> Self {
        Self {
            value: block.clone(),
            partial_json: String::new(),
            has_partial_json: false,
        }
    }

    fn append_text_field(&mut self, key: &str, chunk: &str) {
        let Some(obj) = self.value.as_object_mut() else {
            return;
        };
        let entry = obj
            .entry(key)
            .or_insert_with(|| Value::String(String::new()));
        if let Some(existing) = entry.as_str() {
            let mut next = existing.to_string();
            next.push_str(chunk);
            *entry = Value::String(next);
        }
    }

    fn append_citation(&mut self, citation: Option<&Value>) {
        let Some(citation) = citation else {
            return;
        };
        let Some(obj) = self.value.as_object_mut() else {
            return;
        };
        let entry = obj
            .entry("citations")
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(arr) = entry.as_array_mut() {
            arr.push(citation.clone());
        }
    }

    fn append_partial_json(&mut self, chunk: &str) {
        self.has_partial_json = true;
        self.partial_json.push_str(chunk);
    }

    fn finalize_input(&mut self) {
        if !self.has_partial_json {
            return;
        }
        self.has_partial_json = false;
        let parsed = if self.partial_json.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(&self.partial_json).unwrap_or_else(|_| json!({}))
        };
        if let Some(obj) = self.value.as_object_mut() {
            obj.insert("input".to_string(), parsed);
        }
    }

    fn apply_delta(&mut self, delta: &Value) {
        let kind = delta.get("type").and_then(Value::as_str).unwrap_or("");
        if let Some((_, field)) = TEXT_DELTA_FIELDS.iter().find(|(k, _)| *k == kind) {
            let chunk = delta.get(*field).and_then(Value::as_str).unwrap_or("");
            self.append_text_field(field, chunk);
            return;
        }
        if kind == "input_json_delta" {
            let chunk = delta
                .get("partial_json")
                .and_then(Value::as_str)
                .unwrap_or("");
            self.append_partial_json(chunk);
        } else if kind == "citations_delta" {
            self.append_citation(delta.get("citation"));
        }
    }
}

pub(crate) struct ClaudeSegmentResult {
    pub(crate) stop_reason: String,
    pub(crate) content_blocks: Vec<Value>,
}

pub(crate) struct ClaudeTurnTotals {
    text: String,
    thinking: String,
    pending_text_sep: bool,
    pub(crate) file_ids: Vec<String>,
    seen_file_ids: HashSet<String>,
    model: String,
    stop_reason: String,
    pub(crate) container_id: Option<String>,
    invalidated_container_id: Option<String>,
    segments_completed: usize,
    pub(crate) continuations: usize,
    usage_raw: Map<String, Value>,
}

impl ClaudeTurnTotals {
    pub(crate) fn new(default_model: &str, initial_container_id: Option<String>) -> Self {
        Self {
            text: String::new(),
            thinking: String::new(),
            pending_text_sep: false,
            file_ids: Vec::new(),
            seen_file_ids: HashSet::new(),
            model: default_model.to_string(),
            stop_reason: String::new(),
            container_id: initial_container_id,
            invalidated_container_id: None,
            segments_completed: 0,
            continuations: 0,
            usage_raw: Map::new(),
        }
    }

    pub(crate) fn invalidate_container(&mut self, events: &UnboundedSender<LiveChatStreamEvent>) {
        if let Some(dead) = self.container_id.take() {
            self.invalidated_container_id = Some(dead);
            let _ = events.send(LiveChatStreamEvent::ContainerUpdated { container_id: None });
        }
    }

    pub(crate) fn has_no_output(&self) -> bool {
        [
            self.text.is_empty(),
            self.thinking.is_empty(),
            self.file_ids.is_empty(),
        ]
        .into_iter()
        .all(|empty| empty)
    }

    fn record_file_id(&mut self, file_id: String) {
        if self.seen_file_ids.insert(file_id.clone()) {
            self.file_ids.push(file_id);
        }
    }

    fn record_container_id(
        &mut self,
        container_id: Option<String>,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let Some(id) = container_id else {
            return;
        };
        if [
            self.container_id.as_deref(),
            self.invalidated_container_id.as_deref(),
        ]
        .contains(&Some(id.as_str()))
        {
            return;
        }
        self.container_id = Some(id.clone());
        let _ = events.send(LiveChatStreamEvent::ContainerUpdated {
            container_id: Some(id),
        });
    }

    fn merge_segment_usage(&mut self, seg_usage: Map<String, Value>) {
        if self.segments_completed == 0 {
            self.usage_raw = seg_usage;
        } else {
            sum_usage_map(&mut self.usage_raw, &seg_usage);
        }
        self.segments_completed += 1;
    }

    pub(crate) fn prepare_continuation(&mut self) {
        self.continuations += 1;
        if !self.text.is_empty() {
            self.pending_text_sep = true;
        }
    }

    pub(crate) fn into_row(
        mut self,
        prompt: String,
        secs: Option<u64>,
        files: Vec<RowFile>,
    ) -> JobRow {
        let finish = default_finish_reason(claude_finish_reason(&self.stop_reason));
        let error = row_error_for_stop(&self.stop_reason, &self.text, &files, &finish);
        if self.continuations > 0 {
            self.usage_raw.insert(
                "pause_turn_continuations".to_string(),
                json!(self.continuations),
            );
        }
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
            replay_steps: Vec::new(),
        }
    }
}

fn row_error_for_stop(
    stop_reason: &str,
    text: &str,
    files: &[RowFile],
    finish: &str,
) -> Option<Value> {
    if !text.is_empty() {
        return None;
    }
    if stop_reason == "refusal" {
        return Some(json!("Das Modell hat die Antwort abgelehnt."));
    }
    (stop_reason != "pause_turn" && files.is_empty())
        .then(|| json!(format!("Keine Antwort (Abschlussgrund: {finish})")))
}

pub(crate) struct ClaudeStreamAcc<'a> {
    totals: &'a mut ClaudeTurnTotals,
    blocks: BTreeMap<usize, RawContentBlock>,
    stop_reason: String,
    usage_raw: Map<String, Value>,
    can_reset: bool,
    pub(crate) saw_expired_container_error: bool,
}

impl<'a> ClaudeStreamAcc<'a> {
    pub(crate) fn new(totals: &'a mut ClaudeTurnTotals, can_reset: bool) -> Self {
        Self {
            totals,
            blocks: BTreeMap::new(),
            stop_reason: String::new(),
            usage_raw: Map::new(),
            can_reset,
            saw_expired_container_error: false,
        }
    }

    fn apply_content_block_start(
        &mut self,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let Some(block) = value.get("content_block") else {
            return;
        };
        if [
            self.can_reset,
            self.totals.container_id.is_some(),
            is_container_unavailable_tool_error(block),
        ]
        .into_iter()
        .all(|ok| ok)
        {
            self.saw_expired_container_error = true;
            self.totals.invalidate_container(events);
        }
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        if kind.contains("tool") && !self.totals.text.is_empty() {
            self.totals.pending_text_sep = true;
        }
        for file_id in extract_tool_result_file_ids(block) {
            self.totals.record_file_id(file_id);
        }
        let idx = block_index(value, self.blocks.len());
        self.blocks.insert(idx, RawContentBlock::new(block));
    }

    fn apply_content_delta(
        &mut self,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let Some(delta) = value.get("delta") else {
            return;
        };
        self.emit_stream_delta(delta, events);
        if let Some(idx) = value.get("index").and_then(Value::as_u64)
            && let Some(block) = self.blocks.get_mut(&(idx as usize))
        {
            block.apply_delta(delta);
        }
    }

    fn emit_stream_delta(&mut self, delta: &Value, events: &UnboundedSender<LiveChatStreamEvent>) {
        let kind = delta.get("type").and_then(Value::as_str);
        if kind == Some("thinking_delta") {
            let chunk = delta.get("thinking").and_then(Value::as_str).unwrap_or("");
            push_thinking_chunk(&mut self.totals.thinking, chunk, events);
        } else if kind == Some("text_delta") {
            let chunk = delta.get("text").and_then(Value::as_str).unwrap_or("");
            push_text_with_sep(
                &mut self.totals.text,
                &mut self.totals.pending_text_sep,
                chunk,
                events,
            );
        }
    }

    fn apply_content_block_stop(&mut self, value: &Value) {
        if let Some(idx) = value.get("index").and_then(Value::as_u64)
            && let Some(block) = self.blocks.get_mut(&(idx as usize))
        {
            block.finalize_input();
        }
    }

    fn apply_message_start(
        &mut self,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let msg = value.get("message").unwrap_or(&Value::Null);
        copy_non_empty_str(&mut self.totals.model, msg, "model");
        self.totals
            .record_container_id(extract_container_id(msg), events);
        if let Some(usage) = msg.get("usage") {
            merge_usage_object(&mut self.usage_raw, usage);
        }
    }

    fn apply_message_delta(
        &mut self,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) {
        let delta = value.get("delta");
        let container_id = delta
            .and_then(extract_container_id)
            .or_else(|| extract_container_id(value));
        self.totals.record_container_id(container_id, events);
        if let Some(delta_obj) = delta {
            copy_non_empty_str(&mut self.stop_reason, delta_obj, "stop_reason");
        }
        if let Some(usage) = value.get("usage") {
            merge_usage_object(&mut self.usage_raw, usage);
        }
    }

    fn apply_stream_error(&mut self, value: &Value) -> CoreError {
        self.saw_expired_container_error = is_expired_container_sse_error(value);
        let msg = extract_nested_error(value)
            .unwrap_or_else(|| "Die Claude-Antwort ist fehlgeschlagen.".to_string());
        make_provider_error(Provider::Claude, msg)
    }

    fn dispatch_event(
        &mut self,
        kind: &str,
        value: &Value,
        events: &UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError> {
        if kind == "error" {
            return Err(self.apply_stream_error(value));
        }
        if let Some((_, handler)) = SSE_HANDLERS.iter().find(|(name, _)| *name == kind) {
            handler(self, value, events);
        }
        if [
            self.can_reset,
            self.saw_expired_container_error,
            self.totals.has_no_output(),
        ]
        .into_iter()
        .all(|ok| ok)
        {
            return Err(make_provider_error(
                Provider::Claude,
                "Sandbox-Container nicht verfügbar (unavailable).",
            ));
        }
        Ok(())
    }

    pub(crate) fn apply_event(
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
        self.dispatch_event(kind, &value, events)
    }

    pub(crate) fn finish(self) -> ClaudeSegmentResult {
        let content_blocks = self
            .blocks
            .into_values()
            .map(|mut block| {
                block.finalize_input();
                block.value
            })
            .collect();
        self.totals.stop_reason = self.stop_reason.clone();
        self.totals.merge_segment_usage(self.usage_raw);
        ClaudeSegmentResult {
            stop_reason: self.stop_reason,
            content_blocks,
        }
    }
}
