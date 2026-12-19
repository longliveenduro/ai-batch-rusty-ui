//! Gemini Batch API (`generateContent`, 50-%-Rabatt).
//!
//! Baut JSONL-Anfragen direkt im Speicher in stabiler Prefix-Reihenfolge
//! `[System] [Dateien in fester Reihenfolge] [Prompt]`, lädt sie über die
//! Files API hoch und startet, pollt oder bricht den Batch ab.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::CoreError;
use crate::artifacts::ArtifactStore;
use crate::gemini::parser::parse_batch_results;
use crate::gemini::transport::{GeminiTransport, file_uri_for, normalize_batch_state};
use crate::logging::size_text;
use crate::provider::{BatchJobHandle, BatchPollResult, BatchStartRequest, UploadedFile};
use crate::records::{JobStatus, keyed_prompts};

const DEFAULT_MIME_TYPE: &str = "application/pdf";

fn is_custom_thinking_effort(effort: Option<&str>) -> Option<&str> {
    effort
        .map(str::trim)
        .filter(|val| !val.is_empty() && !val.eq_ignore_ascii_case("Standard"))
}

fn file_part(file: &UploadedFile, base_url: &str) -> Value {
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

fn build_single_batch_request(request: &BatchStartRequest, prompt: &str, base_url: &str) -> Value {
    let mut parts: Vec<Value> = request
        .files
        .iter()
        .map(|file| file_part(file, base_url))
        .collect();
    parts.push(json!({ "text": prompt }));

    let mut generation_config = serde_json::Map::new();
    generation_config.insert(
        "max_output_tokens".to_string(),
        json!(request.max_output_tokens),
    );
    if let Some(level) = is_custom_thinking_effort(request.thinking_effort.as_deref()) {
        generation_config.insert(
            "thinking_config".to_string(),
            json!({ "thinking_level": level }),
        );
    }

    let mut body = serde_json::Map::new();
    if !request.system.is_empty() {
        body.insert(
            "system_instruction".to_string(),
            json!({ "parts": [{ "text": request.system }] }),
        );
    }
    body.insert(
        "contents".to_string(),
        json!([{ "role": "user", "parts": parts }]),
    );
    body.insert(
        "generation_config".to_string(),
        Value::Object(generation_config),
    );
    if request.enable_code_execution {
        body.insert("tools".to_string(), json!([{ "code_execution": {} }]));
    }
    Value::Object(body)
}

/// Erzeugt den JSONL-Inhalt für einen Gemini-Batch direkt im Speicher.
///
/// UTF-8-Umlaute bleiben unescaped lesbar; die Dateien stehen in jeder Anfrage
/// vor dem Prompt für stabiles Prefix-Caching.
pub fn build_batch_jsonl(
    request: &BatchStartRequest,
    base_url: &str,
) -> Result<(String, BTreeMap<String, String>), CoreError> {
    let keyed = keyed_prompts(&request.prompts);
    let mut lines = Vec::with_capacity(keyed.len());
    for (key, prompt) in &keyed {
        let req_obj = build_single_batch_request(request, prompt, base_url);
        let line =
            serde_json::to_string(&json!({ "key": key, "request": req_obj })).map_err(|err| {
                CoreError::Validation(format!(
                    "Batch-JSONL konnte nicht serialisiert werden: {err}"
                ))
            })?;
        lines.push(line);
    }
    Ok((lines.join("\n"), keyed))
}

/// Startet einen Gemini-Batch über JSONL-Upload und `:batchGenerateContent`.
pub async fn start_gemini_batch(
    transport: &dyn GeminiTransport,
    base_url: &str,
    request: &BatchStartRequest,
) -> Result<BatchJobHandle, CoreError> {
    let (jsonl, keyed) = build_batch_jsonl(request, base_url)?;
    tracing::info!(
        requests = keyed.len(),
        size = %size_text(jsonl.len() as u64),
        "Gemini: Lade Batch-JSONL hoch"
    );
    let uploaded = transport
        .upload_file(&request.label, jsonl.as_bytes(), "jsonl")
        .await?;
    let job = transport
        .create_batch(&request.model, &uploaded.name, &request.label)
        .await?;
    tracing::info!(
        job = %job.name,
        model = %request.model,
        input_file = %uploaded.name,
        "Gemini: Batch angelegt"
    );
    Ok(BatchJobHandle::batch(job.name, keyed))
}

/// Fragt den Status eines Gemini-Batches ab und sichert ggf. erzeugte Bild-Artefakte.
pub async fn poll_gemini_batch(
    transport: &dyn GeminiTransport,
    artifacts: &ArtifactStore,
    handle: &BatchJobHandle,
) -> Result<BatchPollResult, CoreError> {
    let job = transport.get_batch(&handle.job_name).await?;
    let provider_state = normalize_batch_state(&job.state);
    let status = JobStatus::from_provider_state(Some(&provider_state), false);

    let rows = if provider_state == "JOB_STATE_SUCCEEDED"
        && let Some(ref output_file) = job.responses_file
    {
        let raw = transport.download_file(output_file).await?;
        Some(parse_batch_results(
            &raw,
            &handle.prompts,
            Some((artifacts, &handle.job_name)),
        )?)
    } else {
        None
    };

    Ok(BatchPollResult {
        status,
        provider_state,
        rows,
        error: job.error,
        api_model: job.model,
    })
}

/// Bricht einen laufenden Gemini-Batch ab.
pub async fn cancel_gemini_batch(
    transport: &dyn GeminiTransport,
    handle: &BatchJobHandle,
) -> Result<(), CoreError> {
    transport.cancel_batch(&handle.job_name).await?;
    Ok(())
}
