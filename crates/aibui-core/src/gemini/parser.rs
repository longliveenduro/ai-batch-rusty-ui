//! Ergebnis-Parser für Gemini Batch (`generateContent`) und Hintergrund (`interactions`).
//!
//! Portiert `ai-batch-ui/src/aibui/rows.py` mit Toleranz gegenüber camelCase und
//! snake_case, sauberer Trennung von Code-/Bild-Blöcken sowie Tool-Use-Token.

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use crate::artifacts::ArtifactStore;
use crate::gemini::images::{extract_batch_images, extract_interaction_images, save_gemini_images};
use crate::records::{JobRow, RowFile, TokenUsage, sort_rows};

fn pick_value<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|key| obj.get(*key))
        .filter(|value| !value.is_null())
}

fn pick_u64(obj: &Value, keys: &[&str]) -> u64 {
    pick_value(obj, keys).and_then(Value::as_u64).unwrap_or(0)
}

fn pick_str<'a>(obj: &'a Value, keys: &[&str], default: &'a str) -> &'a str {
    pick_value(obj, keys)
        .and_then(Value::as_str)
        .unwrap_or(default)
}

/// Verbindet Textblöcke einer Antwort; `None` markiert Nicht-Text-Teile (Code, Bild)
/// und fügt zwischen zwei Textblöcken genau eine Leerzeile ein.
pub fn join_text_pieces(pieces: impl IntoIterator<Item = Option<String>>) -> String {
    let mut result = String::new();
    let mut gap = "";
    for piece in pieces {
        match piece {
            None => gap = "\n\n",
            Some(text) => {
                if !result.is_empty() {
                    result.push_str(gap);
                }
                result.push_str(&text);
                gap = "";
            }
        }
    }
    result
}

fn row_error(
    explicit: Option<Value>,
    text: &str,
    finish: &str,
    files: &[RowFile],
) -> Option<Value> {
    if explicit.is_some() {
        return explicit;
    }
    if !text.is_empty() || !files.is_empty() {
        None
    } else {
        Some(Value::String(format!(
            "Keine Antwort (finishReason: {finish})"
        )))
    }
}

fn non_thought_parts(candidate: &Value) -> &[Value] {
    candidate
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn extract_batch_text(parts: &[Value]) -> String {
    let pieces = parts
        .iter()
        .filter(|part| {
            !part
                .get("thought")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
        .map(|part| {
            part.get("text")
                .and_then(Value::as_str)
                .map(ToString::to_string)
        });
    join_text_pieces(pieces)
}

pub(crate) fn parse_batch_usage(usage_val: &Value) -> TokenUsage {
    TokenUsage {
        input: pick_u64(usage_val, &["promptTokenCount", "prompt_token_count"]),
        cached: pick_u64(
            usage_val,
            &[
                "cachedContentTokenCount",
                "cached_content_token_count",
                "totalCachedTokens",
                "total_cached_tokens",
            ],
        ),
        thinking: pick_u64(usage_val, &["thoughtsTokenCount", "thoughts_token_count"]),
        output: pick_u64(
            usage_val,
            &["candidatesTokenCount", "candidates_token_count"],
        ),
        tool: pick_u64(
            usage_val,
            &["toolUsePromptTokenCount", "tool_use_prompt_token_count"],
        ),
        raw: usage_val.clone(),
    }
}

/// Überführt eine einzelne JSONL-Ergebniszeile der Gemini Batch API in eine [`JobRow`].
pub fn parse_batch_line(
    value: &Value,
    prompts: &BTreeMap<String, String>,
    artifacts: Option<(&ArtifactStore, &str)>,
) -> JobRow {
    let key = value.get("key").and_then(Value::as_str).unwrap_or("?");
    let resp = value
        .get("response")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let usage_val = pick_value(&resp, &["usageMetadata", "usage_metadata"])
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let candidate = resp
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .cloned()
        .unwrap_or(Value::Null);
    let parts = non_thought_parts(&candidate);
    let text = extract_batch_text(parts);
    let finish = pick_str(&candidate, &["finishReason", "finish_reason"], "unbekannt").to_string();
    let model = pick_str(&resp, &["modelVersion", "model_version"], "unbekannt").to_string();
    let files = match artifacts {
        Some((store, entry_name)) => {
            save_gemini_images(store, entry_name, key, &extract_batch_images(parts))
        }
        None => Vec::new(),
    };
    let explicit_error = value.get("error").filter(|v| !v.is_null()).cloned();

    JobRow {
        key: key.to_string(),
        prompt: prompts.get(key).cloned().unwrap_or_default(),
        error: row_error(explicit_error, &text, &finish, &files),
        text,
        thinking: None,
        model,
        finish,
        usage: parse_batch_usage(&usage_val),
        secs: None,
        files,
        replay_steps: Vec::new(),
    }
}

/// Parst eine heruntergeladene Batch-JSONL-Antwort und sortiert die Zeilen numerisch.
pub fn parse_batch_results(
    raw: &[u8],
    prompts: &BTreeMap<String, String>,
    artifacts: Option<(&ArtifactStore, &str)>,
) -> Result<Vec<JobRow>, crate::CoreError> {
    let text = std::str::from_utf8(raw).map_err(|err| crate::CoreError::Provider {
        provider: "Gemini".to_string(),
        message: format!("Batch-Ergebnisdatei ist kein gültiges UTF-8: {err}"),
    })?;
    let mut rows = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value =
            serde_json::from_str(trimmed).map_err(|err| crate::CoreError::Provider {
                provider: "Gemini".to_string(),
                message: format!("Ungültige JSONL-Zeile in Batch-Ergebnissen: {err}"),
            })?;
        rows.push(parse_batch_line(&parsed, prompts, artifacts));
    }
    sort_rows(&mut rows);
    Ok(rows)
}

fn push_step_pieces(step: &Value, out: &mut Vec<Option<String>>) {
    let kind = step.get("type").and_then(Value::as_str).unwrap_or_default();
    if kind == "model_output" {
        if let Some(contents) = step.get("content").and_then(Value::as_array) {
            for item in contents {
                let piece = if item.get("type").and_then(Value::as_str) == Some("text") {
                    Some(
                        item.get("text")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    )
                } else {
                    None
                };
                out.push(piece);
            }
        }
    } else if kind.contains("code_execution") {
        out.push(None);
    }
}

fn interaction_text(value: &Value) -> String {
    let Some(steps) = value.get("steps").and_then(Value::as_array) else {
        return pick_str(value, &["output_text", "outputText"], "").to_string();
    };
    if steps.is_empty() {
        return pick_str(value, &["output_text", "outputText"], "").to_string();
    }
    let mut pieces = Vec::new();
    for step in steps {
        push_step_pieces(step, &mut pieces);
    }
    join_text_pieces(pieces)
}

fn single_error_text(err: &Value) -> String {
    match err {
        Value::Object(map) => map
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| map.get("code").and_then(Value::as_str))
            .unwrap_or_default()
            .to_string(),
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn push_unique_error(err: &Value, seen: &mut HashSet<String>, collected: &mut Vec<String>) {
    let msg = single_error_text(err);
    if !msg.is_empty() && seen.insert(msg.clone()) {
        collected.push(msg);
    }
}

/// Sammelt eindeutige Fehlertexte aus `errors` und `steps[].error`.
pub fn interaction_errors(value: &Value) -> String {
    let mut seen = HashSet::new();
    let mut collected = Vec::new();
    if let Some(errors) = value.get("errors").and_then(Value::as_array) {
        for err in errors {
            push_unique_error(err, &mut seen, &mut collected);
        }
    }
    if let Some(steps) = value.get("steps").and_then(Value::as_array) {
        for err in steps.iter().filter_map(|step| step.get("error")) {
            push_unique_error(err, &mut seen, &mut collected);
        }
    }
    collected.join("; ")
}

fn interaction_finish(status: &str) -> String {
    match status {
        "completed" => "STOP".to_string(),
        "incomplete" => "MAX_TOKENS".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

fn parse_interaction_usage(usage_val: &Value) -> TokenUsage {
    TokenUsage {
        input: pick_u64(usage_val, &["total_input_tokens", "totalInputTokens"]),
        cached: pick_u64(usage_val, &["total_cached_tokens", "totalCachedTokens"]),
        thinking: pick_u64(usage_val, &["total_thought_tokens", "totalThoughtTokens"]),
        output: pick_u64(usage_val, &["total_output_tokens", "totalOutputTokens"]),
        tool: pick_u64(usage_val, &["total_tool_use_tokens", "totalToolUseTokens"]),
        raw: usage_val.clone(),
    }
}

/// Überführt eine beendete Interaktion der Interactions API in eine [`JobRow`].
pub fn parse_interaction(
    value: &Value,
    key: &str,
    prompts: &BTreeMap<String, String>,
    artifacts: Option<(&ArtifactStore, &str)>,
) -> JobRow {
    let status = value
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unbekannt");
    let usage_val = value
        .get("usage")
        .filter(|v| v.is_object())
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let text = interaction_text(value);
    let finish = interaction_finish(status);
    let err_text = interaction_errors(value);
    let explicit_error = if !err_text.is_empty() {
        Some(Value::String(err_text))
    } else if status == "failed" {
        Some(Value::String(
            "Die Interaktion ist fehlgeschlagen.".to_string(),
        ))
    } else {
        None
    };
    let steps = value
        .get("steps")
        .and_then(Value::as_array)
        .map_or([].as_slice(), Vec::as_slice);
    let files = match artifacts {
        Some((store, entry_name)) => {
            save_gemini_images(store, entry_name, key, &extract_interaction_images(steps))
        }
        None => Vec::new(),
    };

    JobRow {
        key: key.to_string(),
        prompt: prompts.get(key).cloned().unwrap_or_default(),
        error: row_error(explicit_error, &text, &finish, &files),
        text,
        thinking: None,
        model: pick_str(value, &["model"], "unbekannt").to_string(),
        finish,
        usage: parse_interaction_usage(&usage_val),
        secs: None,
        files,
        replay_steps: Vec::new(),
    }
}

/// Liest den Antworttext eines `generateContent`-Aufrufs ohne Denk-Teile (Auto-Naming).
pub fn extract_generate_content_text(response: &Value) -> String {
    let candidate = response
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .unwrap_or(&Value::Null);
    let parts = non_thought_parts(candidate);
    let mut text = String::new();
    for part in parts {
        if part
            .get("thought")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        if let Some(chunk) = part.get("text").and_then(Value::as_str) {
            text.push_str(chunk);
        }
    }
    text
}
