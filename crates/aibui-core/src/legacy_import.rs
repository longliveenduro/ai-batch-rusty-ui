//! Toleranter Importer für bestehende `data/batch_jobs.json`-Dateien aus `ai-batch-ui`.
//!
//! Ältere Einträge können Felder wie `provider`, `pdfs`, `system`, `think`,
//! `max_out` oder `mode` weglassen; `error` kann ein String oder ein JSON-Objekt
//! sein. Alle diese Varianten werden sicher eingelesen.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use crate::CoreError;
use crate::provider::{ExecutionMode, Provider};
use crate::records::{JobEntry, JobRow, JobStatus, RowFile, TokenUsage};

/// Liest eine `batch_jobs.json`-Datei vom Dateisystem.
pub fn read_legacy_batch_jobs(path: &Path) -> Result<Vec<JobEntry>, CoreError> {
    let content = std::fs::read_to_string(path)?;
    parse_legacy_batch_jobs(&content)
}

/// Parst den JSON-Text einer `batch_jobs.json`-Datei in [`JobEntry`]-Strukturen.
pub fn parse_legacy_batch_jobs(json_str: &str) -> Result<Vec<JobEntry>, CoreError> {
    let root: Value = serde_json::from_str(json_str)
        .map_err(|err| CoreError::Import(format!("Ungültiges JSON: {err}")))?;
    let arr = root
        .as_array()
        .ok_or_else(|| CoreError::Import("Erwartet wird eine JSON-Liste von Jobs.".to_string()))?;

    let mut jobs = Vec::with_capacity(arr.len());
    for (idx, item) in arr.iter().enumerate() {
        let entry = parse_entry(item, idx)?;
        jobs.push(entry);
    }
    Ok(jobs)
}

fn opt_string(obj: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn opt_u64(obj: &serde_json::Map<String, Value>, key: &str) -> u64 {
    obj.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn parse_files_list(obj: &serde_json::Map<String, Value>) -> Vec<String> {
    if let Some(arr) = obj.get("pdfs").and_then(Value::as_array) {
        return arr
            .iter()
            .filter_map(Value::as_str)
            .map(ToString::to_string)
            .collect();
    }
    if let Some(pdf) = obj.get("pdf").and_then(Value::as_str) {
        return pdf
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();
    }
    Vec::new()
}

fn parse_string_map(obj: &serde_json::Map<String, Value>, key: &str) -> BTreeMap<String, String> {
    obj.get(key)
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_opt_string_map(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Option<BTreeMap<String, String>> {
    let map = parse_string_map(obj, key);
    if map.is_empty() { None } else { Some(map) }
}

fn parse_row_file(value: &Value) -> Option<RowFile> {
    let obj = value.as_object()?;
    let id = opt_string(obj, "id")?;
    Some(RowFile {
        id,
        name: opt_string(obj, "name"),
        path: opt_string(obj, "path"),
        size: obj.get("size").and_then(Value::as_u64),
        error: opt_string(obj, "error"),
    })
}

fn parse_row(value: &Value) -> Option<JobRow> {
    let obj = value.as_object()?;
    let key = opt_string(obj, "key")?;
    let files = obj
        .get("files")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_row_file).collect())
        .unwrap_or_default();

    let usage = TokenUsage {
        input: opt_u64(obj, "in"),
        cached: opt_u64(obj, "cached"),
        thinking: opt_u64(obj, "think"),
        output: opt_u64(obj, "out"),
        tool: opt_u64(obj, "tool"),
        raw: obj.get("usage").cloned().unwrap_or(Value::Null),
    };

    Some(JobRow {
        key,
        prompt: opt_string(obj, "prompt").unwrap_or_default(),
        text: opt_string(obj, "text").unwrap_or_default(),
        thinking: opt_string(obj, "thinking"),
        model: opt_string(obj, "model").unwrap_or_else(|| "unbekannt".to_string()),
        finish: opt_string(obj, "finish").unwrap_or_default(),
        usage,
        error: obj.get("error").filter(|v| !v.is_null()).cloned(),
        secs: obj.get("secs").and_then(Value::as_u64),
        files,
        replay_steps: Vec::new(),
    })
}

fn parse_entry(value: &Value, idx: usize) -> Result<JobEntry, CoreError> {
    let obj = value
        .as_object()
        .ok_or_else(|| CoreError::Import(format!("Eintrag {idx} ist kein JSON-Objekt.")))?;
    let name = opt_string(obj, "name")
        .ok_or_else(|| CoreError::Import(format!("Eintrag {idx}: Pflichtfeld „name“ fehlt.")))?;

    let provider = obj
        .get("provider")
        .and_then(Value::as_str)
        .and_then(Provider::from_name_ci)
        .unwrap_or(Provider::Gemini);

    let interactions = parse_opt_string_map(obj, "interactions");
    let raw_mode = obj.get("mode").and_then(Value::as_str);
    let is_legacy_sync = matches!(raw_mode, Some("sync"));
    let mode = match raw_mode {
        Some("background") => ExecutionMode::Background,
        Some("live_chat") => ExecutionMode::LiveChat,
        Some("batch") | Some("sync") => ExecutionMode::Batch,
        _ if interactions.is_some() => ExecutionMode::Background,
        _ => ExecutionMode::Batch,
    };

    let provider_state = opt_string(obj, "state");
    let status = JobStatus::from_provider_state(provider_state.as_deref(), is_legacy_sync);

    let rows = obj
        .get("rows")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_row).collect())
        .unwrap_or_default();

    Ok(JobEntry {
        name,
        provider,
        mode,
        label: opt_string(obj, "label").unwrap_or_default(),
        model: opt_string(obj, "model").unwrap_or_default(),
        files: parse_files_list(obj),
        file_paths: Vec::new(),
        prompts: parse_string_map(obj, "prompts"),
        system: opt_string(obj, "system").unwrap_or_default(),
        think: opt_string(obj, "think").unwrap_or_default(),
        max_out: obj.get("max_out").and_then(Value::as_u64).unwrap_or(0) as u32,
        cache: obj.get("cache").and_then(Value::as_bool),
        code: obj.get("code").and_then(Value::as_bool),
        interactions,
        description: opt_string(obj, "description"),
        created: opt_string(obj, "created").unwrap_or_default(),
        status,
        provider_state,
        api_model: opt_string(obj, "api_model"),
        container_id: None,
        error: obj.get("error").filter(|v| !v.is_null()).cloned(),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_legacy_and_modern_entries() {
        let json = r#"[
  {
    "name": "batches/legacy-1",
    "label": "Alter Lauf",
    "model": "gemini-4-argon",
    "pdf": "a.pdf, b.pdf",
    "prompts": { "prompt-1": "Fasse zusammen" },
    "created": "2026-10-19T12:00:00",
    "state": "JOB_STATE_SUCCEEDED",
    "rows": [
      {
        "key": "prompt-1",
        "prompt": "Fasse zusammen",
        "text": "Kurzfassung",
        "model": "gemini-4-argon",
        "finish": "STOP",
        "in": 1200,
        "cached": 200,
        "think": 50,
        "out": 300,
        "error": null
      }
    ]
  },
  {
    "name": "msgbatch_123",
    "provider": "Claude",
    "mode": "batch",
    "label": "Mit Artefakt",
    "model": "claude-sonnet-5-5",
    "pdfs": ["daten.csv"],
    "prompts": { "prompt-1": "Erstelle Report" },
    "system": "Sei präzise",
    "think": "high",
    "max_out": 32768,
    "cache": true,
    "code": true,
    "created": "2026-12-18T09:30:00",
    "state": "ended",
    "error": { "code": 500, "message": "Teilfehler" },
    "rows": [
      {
        "key": "prompt-1",
        "prompt": "Erstelle Report",
        "text": "",
        "model": "claude-sonnet-5-5",
        "finish": "STOP",
        "in": 500,
        "cached": 100,
        "think": 0,
        "out": 200,
        "tool": 40,
        "usage": { "cache_creation_input_tokens": 50 },
        "error": null,
        "files": [
          { "id": "file_1", "name": "report.pdf", "path": "artifacts/msgbatch_123/prompt-1/file_1/report.pdf", "size": 4096 }
        ]
      }
    ]
  }
]"#;

        let jobs = parse_legacy_batch_jobs(json).expect("Legacy-JSON muss parsen");
        assert_eq!(jobs.len(), 2);

        let old = &jobs[0];
        assert_eq!(old.provider, Provider::Gemini);
        assert_eq!(old.mode, ExecutionMode::Batch);
        assert_eq!(old.files, vec!["a.pdf", "b.pdf"]);
        assert_eq!(old.status, JobStatus::Succeeded);
        assert_eq!(old.rows[0].usage.input, 1200);

        let modern = &jobs[1];
        assert_eq!(modern.provider, Provider::Claude);
        assert_eq!(modern.cache, Some(true));
        assert_eq!(modern.code, Some(true));
        assert_eq!(modern.rows[0].usage.tool, 40);
        assert_eq!(modern.rows[0].files.len(), 1);
        assert_eq!(modern.rows[0].files[0].name.as_deref(), Some("report.pdf"));
        assert!(modern.error.is_some());
    }
}
