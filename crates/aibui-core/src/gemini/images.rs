//! Extraktion und lokale Ablage von Bildern aus Gemini-Code-Execution-Antworten.
//!
//! Portiert `ai-batch-ui/src/aibui/gemini_images.py`. Base64-Bilddaten verlassen
//! dieses Modul niemals: Weder `JobRow` noch SQLite noch Logs enthalten sie.

use std::collections::{BTreeMap, HashSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

use crate::artifacts::ArtifactStore;
use crate::file_cache::sha256_hex;
use crate::logging::mask_secrets;
use crate::records::RowFile;

/// Länge der verwendeten SHA-256-Kurz-ID für erzeugte Bilder.
pub const IMAGE_HASH_LENGTH: usize = 16;

fn image_extension(mime_type: &str) -> &'static str {
    match mime_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "img",
    }
}

fn image_of(block: &Value) -> Option<(String, String)> {
    if !block.is_object() {
        return None;
    }
    let mime = block
        .get("mimeType")
        .or_else(|| block.get("mime_type"))
        .and_then(Value::as_str)?;
    let data = block.get("data").and_then(Value::as_str)?;
    if !mime.starts_with("image/") || data.is_empty() {
        return None;
    }
    Some((mime.to_string(), data.to_string()))
}

fn is_thought_part(part: &Value) -> bool {
    part.get("thought")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// Liest `(mime_type, base64)` aus den Antwort-Teilen von `generateContent`.
///
/// Denk-Teile (`thought: true`) und Nicht-Bild-Blöcke werden ignoriert.
pub fn extract_batch_images(parts: &[Value]) -> Vec<(String, String)> {
    parts
        .iter()
        .filter(|part| !is_thought_part(part))
        .filter_map(|part| part.get("inlineData").or_else(|| part.get("inline_data")))
        .filter_map(image_of)
        .collect()
}

fn step_contents(step: &Value) -> &[Value] {
    let kind = step.get("type").and_then(Value::as_str).unwrap_or_default();
    match kind {
        "model_output" => step
            .get("content")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice),
        "code_execution_result" => step
            .get("result")
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice),
        _ => &[],
    }
}

/// Liest `(mime_type, base64)` aus den Schritten einer Interaktion.
///
/// Berücksichtigt `model_output.content` sowie defensiv Inhaltslisten in
/// `code_execution_result.result`. `user_input` und Top-Level `output_image`
/// werden bewusst ignoriert (analog Issue #131 in `ai-batch-ui`).
pub fn extract_interaction_images(steps: &[Value]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for step in steps {
        for content in step_contents(step) {
            if content.get("type").and_then(Value::as_str) != Some("image") {
                continue;
            }
            if let Some(image) = image_of(content) {
                found.push(image);
            }
        }
    }
    found
}

fn failed_row_file(file_id: String, reason: impl Into<String>) -> RowFile {
    RowFile {
        id: file_id,
        name: None,
        path: None,
        size: None,
        error: Some(mask_secrets(&reason.into())),
    }
}

fn short_hash(bytes: &[u8]) -> String {
    sha256_hex(bytes).chars().take(IMAGE_HASH_LENGTH).collect()
}

fn save_single_image(
    artifacts: &ArtifactStore,
    entry_name: &str,
    row_key: &str,
    index: usize,
    mime_type: &str,
    encoded: &str,
) -> RowFile {
    let Ok(bytes) = STANDARD.decode(encoded.as_bytes()) else {
        tracing::warn!(
            entry = entry_name,
            row = row_key,
            "Ein Bild in der Gemini-Antwort ist kein gültiges Base64 und wurde nicht gesichert"
        );
        return failed_row_file(
            short_hash(encoded.as_bytes()),
            "Die Bilddaten in der Antwort sind kein gültiges Base64.",
        );
    };

    let file_id = short_hash(&bytes);
    if let Some(existing) = artifacts.saved_artifact(entry_name, row_key, &file_id) {
        return existing;
    }

    let filename = format!("bild-{index}.{}", image_extension(mime_type));
    match artifacts.save_artifact(entry_name, row_key, &file_id, &filename, &bytes) {
        Ok(saved) => saved,
        Err(err) => {
            let reason = mask_secrets(&err.to_string());
            tracing::warn!(
                entry = entry_name,
                row = row_key,
                id = %file_id,
                error = %reason,
                "Das Gemini-Bild ließ sich nicht sichern"
            );
            failed_row_file(file_id, reason)
        }
    }
}

/// Sichert die Bilder einer Antwortzeile unter `<data_dir>/artifacts/` und dedupliziert per Hash.
///
/// Erhält die Reihenfolge des ersten Auftretens (`bild-1.png`, `bild-2.jpg`, …).
pub fn save_gemini_images(
    artifacts: &ArtifactStore,
    entry_name: &str,
    row_key: &str,
    images: &[(String, String)],
) -> Vec<RowFile> {
    let mut seen = HashSet::new();
    let mut order = Vec::new();
    let mut by_id = BTreeMap::new();

    for (idx, (mime, encoded)) in images.iter().enumerate() {
        let saved = save_single_image(artifacts, entry_name, row_key, idx + 1, mime, encoded);
        if seen.insert(saved.id.clone()) {
            order.push(saved.id.clone());
            by_id.insert(saved.id.clone(), saved);
        }
    }

    order
        .into_iter()
        .filter_map(|id| by_id.remove(&id))
        .collect()
}
