//! Validierung und Vorbereitung eines neuen Batch- oder Hintergrund-Starts.

use std::collections::HashSet;
use std::path::Path;

use chrono::Local;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::CoreError;
use crate::jobs::factory::unready_provider_message;
use crate::naming::default_label;
use crate::provider::{
    ExecutionMode, Provider, ProviderSpec, provider_spec, validate_files_for_provider,
};
use crate::records::{JobEntry, JobStatus, keyed_prompts};
use crate::talk::{TALK_NEW, split_prompts, unfinished_conversations};

/// Vom Frontend übergebene Eingaben zum Starten eines neuen Jobs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartJobRequest {
    pub provider: Provider,
    pub mode: ExecutionMode,
    pub model: String,
    pub label: String,
    pub file_paths: Vec<String>,
    pub system: String,
    pub prompts_text: String,
    pub think: String,
    pub max_out: u32,
    pub cache: bool,
    pub code: bool,
}

/// Geprüfte und normalisierte Startdaten für Upload und Submission.
#[derive(Debug, Clone)]
pub struct PreparedStart {
    pub provider: Provider,
    pub mode: ExecutionMode,
    pub model: String,
    pub label: String,
    pub files: Vec<String>,
    pub file_paths: Vec<String>,
    pub system: String,
    pub prompts: Vec<String>,
    pub think: String,
    pub max_out: u32,
    pub cache: Option<bool>,
    pub code: Option<bool>,
}

/// Maximales Ausgabe-Token-Budget für einen Anbieter und eine Betriebsart.
pub fn max_output_cap(spec: &ProviderSpec, mode: ExecutionMode) -> u32 {
    if mode == ExecutionMode::Background {
        spec.max_output_tokens_background
            .unwrap_or(spec.max_output_tokens_batch)
    } else {
        spec.max_output_tokens_batch
    }
}

fn validate_provider_and_mode(spec: &ProviderSpec, mode: ExecutionMode) -> Result<(), CoreError> {
    if !spec.batch_ready {
        return Err(CoreError::Validation(unready_provider_message(
            spec.provider,
        )));
    }
    if mode == ExecutionMode::LiveChat {
        return Err(CoreError::Validation(
            "Live-Chat wird nicht über den Batch-Start ausgeführt (geplant für M4).".to_string(),
        ));
    }
    if !spec.supported_modes.contains(&mode) {
        return Err(CoreError::Validation(format!(
            "{} unterstützt den Modus „{}“ nicht.",
            spec.display_name,
            mode.display_name()
        )));
    }
    Ok(())
}

fn validate_prompts(prompts_text: &str) -> Result<Vec<String>, CoreError> {
    let prompts = split_prompts(prompts_text);
    if prompts.is_empty() {
        return Err(CoreError::Validation(
            "Nicht gestartet: Es fehlt noch ein Prompt. Trage ihn im Feld „Prompts“ ein."
                .to_string(),
        ));
    }
    let unfinished = unfinished_conversations(&prompts);
    if !unfinished.is_empty() {
        let list = unfinished
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        return Err(CoreError::Validation(format!(
            "Nicht gestartet: Unter „{TALK_NEW}“ fehlt noch dein neuer Prompt (Prompt {list})."
        )));
    }
    Ok(prompts)
}

fn prepare_files(
    provider: Provider,
    raw_paths: &[String],
) -> Result<(Vec<String>, Vec<String>), CoreError> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    let mut paths = Vec::new();

    for raw in raw_paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_string()) {
            continue;
        }
        let path = Path::new(trimmed);
        if !path.is_file() {
            return Err(CoreError::Validation(format!(
                "Datei nicht gefunden oder nicht lesbar: „{trimmed}“."
            )));
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(trimmed)
            .to_string();
        names.push(name);
        paths.push(trimmed.to_string());
    }

    let problems = validate_files_for_provider(provider, &names);
    if !problems.is_empty() {
        return Err(CoreError::Validation(problems.join("\n")));
    }
    Ok((names, paths))
}

fn resolve_label(typed: &str, provider: Provider, mode: ExecutionMode) -> String {
    let cleaned = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        default_label(provider, mode, Local::now())
    } else {
        cleaned
    }
}

/// Prüft eine Startanfrage vollständig und normalisiert Pfade, Prompts und Label.
pub fn prepare_start(req: StartJobRequest) -> Result<PreparedStart, CoreError> {
    let spec = provider_spec(req.provider);
    validate_provider_and_mode(&spec, req.mode)?;

    let model = req.model.trim().to_string();
    if model.is_empty() {
        return Err(CoreError::Validation(
            "Bitte zuerst ein Modell auswählen.".to_string(),
        ));
    }

    let cap = max_output_cap(&spec, req.mode);
    if req.max_out == 0 || req.max_out > cap {
        return Err(CoreError::Validation(format!(
            "Max. Ausgabe-Token muss zwischen 1 und {cap} liegen."
        )));
    }

    let prompts = validate_prompts(&req.prompts_text)?;
    let (files, file_paths) = prepare_files(req.provider, &req.file_paths)?;
    let think = if req.think.trim().is_empty() {
        "Standard".to_string()
    } else {
        req.think.trim().to_string()
    };

    Ok(PreparedStart {
        provider: req.provider,
        mode: req.mode,
        model,
        label: resolve_label(&req.label, req.provider, req.mode),
        files,
        file_paths,
        system: req.system.trim().to_string(),
        prompts,
        think,
        max_out: req.max_out,
        cache: spec.supports_prompt_cache.then_some(req.cache),
        code: spec.supports_code_execution.then_some(req.code),
    })
}

/// Erzeugt den lokalen SQLite-Platzhalter, solange Upload und Submission noch laufen.
pub fn placeholder_entry(prepared: &PreparedStart) -> JobEntry {
    JobEntry {
        name: format!("lokal/{}", Uuid::new_v4()),
        provider: prepared.provider,
        mode: prepared.mode,
        label: prepared.label.clone(),
        model: prepared.model.clone(),
        files: prepared.files.clone(),
        file_paths: prepared.file_paths.clone(),
        prompts: keyed_prompts(&prepared.prompts),
        system: prepared.system.clone(),
        think: prepared.think.clone(),
        max_out: prepared.max_out,
        cache: prepared.cache,
        code: prepared.code,
        interactions: None,
        description: None,
        created: Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
        status: JobStatus::Submitting,
        provider_state: None,
        api_model: None,
        error: None,
        rows: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::talk::conversation_text;

    fn base_req() -> StartJobRequest {
        StartJobRequest {
            provider: Provider::Gemini,
            mode: ExecutionMode::Batch,
            model: "gemini-4-carbon".to_string(),
            label: "  Mein   Testlauf  ".to_string(),
            file_paths: Vec::new(),
            system: "  Sei präzise  ".to_string(),
            prompts_text: "Frage 1\n---\nFrage 2".to_string(),
            think: "high".to_string(),
            max_out: 32_768,
            cache: true,
            code: true,
        }
    }

    #[test]
    fn validates_provider_readiness_mode_prompts_and_max_out() {
        let mut req = base_req();
        req.provider = Provider::OpenAi;
        assert!(prepare_start(req).unwrap_err().to_string().contains("#4"));

        let mut req = base_req();
        req.mode = ExecutionMode::LiveChat;
        assert!(prepare_start(req).is_err());

        let mut req = base_req();
        req.prompts_text = "  \n---\n  ".to_string();
        assert!(prepare_start(req).is_err());

        let mut req = base_req();
        req.prompts_text = conversation_text(&[("A".to_string(), "B".to_string())], "  ");
        assert!(
            prepare_start(req)
                .unwrap_err()
                .to_string()
                .contains(TALK_NEW)
        );

        let mut req = base_req();
        req.max_out = 40_000;
        assert!(prepare_start(req).is_err());
    }

    #[test]
    fn deduplicates_existing_files_and_builds_placeholder() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("bericht.pdf");
        std::fs::write(&file, b"pdf").unwrap();
        let path_str = file.display().to_string();

        let mut req = base_req();
        req.file_paths = vec![path_str.clone(), path_str.clone()];
        let prepared = prepare_start(req).unwrap();
        assert_eq!(prepared.label, "Mein Testlauf");
        assert_eq!(prepared.files, vec!["bericht.pdf"]);
        assert_eq!(prepared.file_paths, vec![path_str]);
        assert_eq!(prepared.cache, None);
        assert_eq!(prepared.code, Some(true));

        let entry = placeholder_entry(&prepared);
        assert!(entry.name.starts_with("lokal/"));
        assert_eq!(entry.status, JobStatus::Submitting);
        assert_eq!(entry.prompts.len(), 2);
    }

    #[test]
    fn rejects_missing_or_unsupported_files() {
        let mut req = base_req();
        req.file_paths = vec!["/gibts/nicht/datei.pdf".to_string()];
        assert!(prepare_start(req).is_err());

        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("archiv.zip");
        std::fs::write(&zip, b"zip").unwrap();
        let mut req = base_req();
        req.file_paths = vec![zip.display().to_string()];
        assert!(prepare_start(req).unwrap_err().to_string().contains(".zip"));
    }
}
