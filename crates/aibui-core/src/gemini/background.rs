//! Gemini Hintergrund-Modus (Interactions API, Long Decode bis 1.048.576 Token).
//!
//! Portiert `ai-batch-ui/src/aibui/background.py`. Wiederholt Start-Aufrufe
//! ausschließlich bei HTTP `429` (niemals bei `5xx`, um doppelte Interaktionen
//! zu vermeiden).

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use jiff::ZonedDateTime;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::CoreError;
use crate::artifacts::ArtifactStore;
use crate::gemini::cache_control_off_entry;
use crate::gemini::parser::parse_interaction;
use crate::gemini::transport::{GeminiApiError, GeminiTransport, file_uri_for};
use crate::provider::{
    BatchJobHandle, BatchPollResult, BatchStartRequest, UploadedFile, mime_kind,
};
use crate::records::{JobRow, JobStatus, keyed_prompts, prompt_key_number, sort_rows};

/// Zustände, in denen eine Hintergrund-Interaktion noch läuft.
pub const BG_RUNNING_STATES: &[&str] = &["in_progress", "queued"];

const DEFAULT_MIME_TYPE: &str = "application/pdf";
const RATE_LIMIT_STATUS: u16 = 429;
const NOT_FOUND_STATUS: u16 = 404;
const MAX_CREATE_RETRIES: u32 = 2;

fn custom_thinking_effort(effort: Option<&str>) -> Option<&str> {
    effort
        .map(str::trim)
        .filter(|val| !val.is_empty() && !val.eq_ignore_ascii_case("Standard"))
}

/// Dateiverweis der Interactions API (Hintergrund-Modus und Live-Chat).
pub(crate) fn input_part(file: &UploadedFile, base_url: &str) -> Value {
    let mime = if file.mime_type.trim().is_empty() {
        DEFAULT_MIME_TYPE
    } else {
        file.mime_type.as_str()
    };
    json!({
        "type": mime_kind(mime).as_interaction_type(),
        "uri": file_uri_for(base_url, &file.id),
        "mime_type": mime,
    })
}

/// Baut den Anfrage-Body für `POST /v1beta/interactions` in stabiler Prefix-Reihenfolge.
pub fn build_interaction_request(
    request: &BatchStartRequest,
    prompt: &str,
    base_url: &str,
) -> Value {
    let mut input: Vec<Value> = request
        .files
        .iter()
        .map(|file| input_part(file, base_url))
        .collect();
    input.push(json!({ "type": "text", "text": prompt }));

    let mut generation_config = serde_json::Map::new();
    generation_config.insert(
        "max_output_tokens".to_string(),
        json!(request.max_output_tokens),
    );
    if let Some(level) = custom_thinking_effort(request.thinking_effort.as_deref()) {
        generation_config.insert("thinking_level".to_string(), json!(level));
    }

    let mut body = serde_json::Map::new();
    body.insert("model".to_string(), json!(request.model));
    if !request.system.is_empty() {
        body.insert("system_instruction".to_string(), json!(request.system));
    }
    body.insert("input".to_string(), Value::Array(input));
    body.insert(
        "generation_config".to_string(),
        Value::Object(generation_config),
    );
    body.insert("background".to_string(), json!(true));
    body.insert("store".to_string(), json!(true));
    if request.enable_code_execution {
        body.insert("tools".to_string(), json!([{ "type": "code_execution" }]));
    }
    body.extend(cache_control_off_entry(
        request.enable_prompt_cache,
        &request.model,
    ));
    Value::Object(body)
}

async fn create_interaction_with_retry(
    transport: &dyn GeminiTransport,
    request: Value,
    retry_base_delay: Duration,
) -> Result<Value, GeminiApiError> {
    for attempt in 0..MAX_CREATE_RETRIES {
        match transport.create_interaction(request.clone()).await {
            Ok(created) => return Ok(created),
            Err(err) if err.status_code == Some(RATE_LIMIT_STATUS) => {
                let wait = retry_base_delay * (attempt + 1);
                tracing::warn!(
                    status = RATE_LIMIT_STATUS,
                    wait_secs = wait.as_secs_f64(),
                    "Gemini: Ratenbegrenzung beim Start – neuer Versuch"
                );
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
            }
            Err(err) => return Err(err),
        }
    }
    transport.create_interaction(request).await
}

async fn cancel_interaction_ids(
    transport: &dyn GeminiTransport,
    ids: &[String],
) -> Vec<GeminiApiError> {
    let mut errors = Vec::new();
    for id in ids {
        if let Err(err) = transport.cancel_interaction(id).await {
            tracing::warn!(id = %id, error = %err, "Gemini: Abbruch der Interaktion gescheitert");
            errors.push(err);
        }
    }
    errors
}

fn generate_background_name() -> String {
    let stamp = ZonedDateTime::now().strftime("%Y%m%d-%H%M%S");
    let short_hex: String = Uuid::new_v4()
        .simple()
        .to_string()
        .chars()
        .take(4)
        .collect();
    format!("bg-{stamp}-{short_hex}")
}

fn sorted_entries(map: &BTreeMap<String, String>) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> =
        map.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    pairs.sort_by_key(|(key, _)| prompt_key_number(key));
    pairs
}

/// Startet jeden Prompt als eigene Hintergrund-Interaktion.
///
/// Schlägt ein späterer Prompt fehl, werden bereits gestartete Interaktionen sofort
/// wieder abgebrochen, damit keine unbeobachteten Kosten weiterlaufen.
pub async fn start_gemini_background(
    transport: &dyn GeminiTransport,
    base_url: &str,
    retry_base_delay: Duration,
    request: &BatchStartRequest,
) -> Result<BatchJobHandle, CoreError> {
    let keyed = keyed_prompts(&request.prompts);
    let ordered = sorted_entries(&keyed);
    let total = ordered.len();
    let mut started: BTreeMap<String, String> = BTreeMap::new();

    for (key, prompt) in ordered {
        let body = build_interaction_request(request, &prompt, base_url);
        match create_interaction_with_retry(transport, body, retry_base_delay).await {
            Ok(created) => {
                let Some(id) = created.get("id").and_then(Value::as_str) else {
                    let ids: Vec<String> = started.values().cloned().collect();
                    let _ = cancel_interaction_ids(transport, &ids).await;
                    return Err(CoreError::Provider {
                        provider: "Gemini".to_string(),
                        message: "Antwort der Interactions API enthält keine Interaktions-ID."
                            .to_string(),
                    });
                };
                started.insert(key, id.to_string());
                tracing::info!(
                    current = started.len(),
                    total,
                    id,
                    "Gemini: Hintergrund-Lauf gestartet"
                );
            }
            Err(err) => {
                if started.is_empty() {
                    return Err(err.into());
                }
                let ids: Vec<String> = started.values().cloned().collect();
                let count = ids.len();
                tracing::error!(
                    failed_index = count + 1,
                    total,
                    cancel_count = count,
                    error = %err,
                    "Gemini: Hintergrund-Start abgebrochen – laufende Interaktionen werden beendet"
                );
                let _ = cancel_interaction_ids(transport, &ids).await;
                return Err(CoreError::Provider {
                    provider: "Gemini".to_string(),
                    message: format!(
                        "Prompt {} von {total} ließ sich nicht starten ({err}). Die {count} schon gestarteten Läufe wurden abgebrochen.",
                        count + 1
                    ),
                });
            }
        }
    }

    Ok(BatchJobHandle::background(
        generate_background_name(),
        started,
        keyed,
    ))
}

/// Filtert bereits beendete Ergebniszeilen, die nicht erneut geladen werden müssen.
///
/// Zeilen mit einem fehlgeschlagenen Artefakt-Download fehlen bewusst, damit der
/// nächste Poll-Versuch das Bild erneut abruft.
pub fn settled_rows(known: &[JobRow]) -> BTreeMap<String, JobRow> {
    known
        .iter()
        .filter(|row| row.files.iter().all(|file| file.error.is_none()))
        .map(|row| (row.key.clone(), row.clone()))
        .collect()
}

fn aggregate_background_state(running: bool, rows: &[JobRow]) -> (String, Option<Value>) {
    if running {
        return ("in_progress".to_string(), None);
    }
    let finishes: HashSet<&str> = rows.iter().map(|row| row.finish.as_str()).collect();
    if finishes.len() == 1 && finishes.contains("CANCELLED") {
        return ("cancelled".to_string(), None);
    }
    if finishes.len() == 1 && finishes.contains("FAILED") {
        let error = rows.first().and_then(|row| row.error.clone());
        return ("failed".to_string(), error);
    }
    ("completed".to_string(), None)
}

fn api_model_of(rows: &[JobRow]) -> Option<String> {
    rows.iter()
        .map(|row| row.model.as_str())
        .find(|model| !model.is_empty() && *model != "unbekannt")
        .map(ToString::to_string)
}

async fn fetch_interaction_or_404(
    transport: &dyn GeminiTransport,
    interaction_id: &str,
) -> Result<Value, GeminiApiError> {
    match transport.get_interaction(interaction_id).await {
        Ok(value) => Ok(value),
        Err(err) if err.status_code == Some(NOT_FOUND_STATUS) => {
            tracing::warn!(
                id = %interaction_id,
                "Gemini: Interaktion existiert nicht mehr (404)"
            );
            Ok(json!({
                "status": "failed",
                "errors": [{
                    "message": "Die Interaktion gibt es bei Google nicht mehr (gelöscht oder abgelaufen)."
                }]
            }))
        }
        Err(err) => Err(err),
    }
}

/// Pollt alle noch offenen Hintergrund-Interaktionen eines Jobs und aggregiert den Status.
pub async fn poll_gemini_background(
    transport: &dyn GeminiTransport,
    artifacts: &ArtifactStore,
    handle: &BatchJobHandle,
) -> Result<BatchPollResult, CoreError> {
    let interactions = handle.interactions.as_ref().ok_or_else(|| {
        CoreError::Validation("Hintergrund-Handle enthält keine Interaktions-IDs.".to_string())
    })?;
    let mut rows = settled_rows(&handle.known_rows);
    let mut running = false;

    for (key, interaction_id) in sorted_entries(interactions) {
        if rows.contains_key(&key) {
            continue;
        }
        let value = fetch_interaction_or_404(transport, &interaction_id).await?;
        let status = value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if BG_RUNNING_STATES.contains(&status) {
            running = true;
        } else {
            let parsed = parse_interaction(
                &value,
                &key,
                &handle.prompts,
                Some((artifacts, &handle.job_name)),
            );
            rows.insert(key, parsed);
        }
    }

    let mut ordered: Vec<JobRow> = rows.into_values().collect();
    sort_rows(&mut ordered);
    let (provider_state, error) = aggregate_background_state(running, &ordered);
    let api_model = api_model_of(&ordered);

    Ok(BatchPollResult {
        status: JobStatus::from_provider_state(Some(&provider_state), false),
        provider_state,
        rows: Some(ordered),
        error,
        api_model,
    })
}

/// Bricht alle Hintergrund-Interaktionen eines Jobs ab.
///
/// Fehler bereits beendeter Interaktionen zählen nur dann als Gesamtfehler,
/// wenn gar kein Abbruch erfolgreich war.
pub async fn cancel_gemini_background(
    transport: &dyn GeminiTransport,
    handle: &BatchJobHandle,
) -> Result<(), CoreError> {
    let interactions = handle.interactions.as_ref().ok_or_else(|| {
        CoreError::Validation("Hintergrund-Handle enthält keine Interaktions-IDs.".to_string())
    })?;
    let ids: Vec<String> = sorted_entries(interactions)
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let errors = cancel_interaction_ids(transport, &ids).await;
    if errors.len() == ids.len() {
        return Err(errors[0].clone().into());
    }
    Ok(())
}
