//! Validierung und Vorbereitung eines neuen Batch- oder Hintergrund-Starts.

use std::collections::HashSet;
use std::path::Path;

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::CoreError;
use crate::jobs::factory::unready_provider_message;
use crate::naming::{
    AutoNameConfig, default_label, normalize_label_input, resolve_auto_name_config,
};
use crate::provider::{
    ExecutionMode, Provider, ProviderSpec, provider_spec, validate_files_for_provider_with_options,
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
    #[serde(default)]
    pub auto_name: bool,
    #[serde(default)]
    pub name_model: String,
    #[serde(default)]
    pub name_think: String,
}

/// Geprüfte und normalisierte Startdaten für Upload und Submission.
#[derive(Debug, Clone)]
pub struct PreparedStart {
    pub provider: Provider,
    pub mode: ExecutionMode,
    pub model: String,
    pub label: String,
    pub label_was_typed: bool,
    pub auto_name: bool,
    pub name_config: AutoNameConfig,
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

pub(crate) fn prepare_files(
    provider: Provider,
    raw_paths: &[String],
    enable_code_execution: bool,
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

    let problems =
        validate_files_for_provider_with_options(provider, &names, enable_code_execution);
    if !problems.is_empty() {
        return Err(CoreError::Validation(problems.join("\n")));
    }
    Ok((names, paths))
}

fn resolve_label(typed: &str, provider: Provider, mode: ExecutionMode) -> (String, bool) {
    let cleaned = normalize_label_input(typed);
    if cleaned.is_empty() {
        (default_label(provider, mode, &ZonedDateTime::now()), false)
    } else {
        (cleaned, true)
    }
}

fn validate_max_out(max_out: u32, cap: u32) -> Result<(), CoreError> {
    if max_out == 0 || max_out > cap {
        return Err(CoreError::Validation(format!(
            "Max. Ausgabe-Token muss zwischen 1 und {cap} liegen."
        )));
    }
    Ok(())
}

fn normalize_think(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "Standard".to_string()
    } else {
        trimmed.to_string()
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
    validate_max_out(req.max_out, cap)?;

    let prompts = validate_prompts(&req.prompts_text)?;
    let code_active = spec.supports_code_execution && req.code;
    let (files, file_paths) = prepare_files(req.provider, &req.file_paths, code_active)?;
    let think = normalize_think(&req.think);

    let (label, label_was_typed) = resolve_label(&req.label, req.provider, req.mode);
    let name_config = resolve_auto_name_config(&req.name_model, &req.name_think);

    Ok(PreparedStart {
        provider: req.provider,
        mode: req.mode,
        model,
        label,
        label_was_typed,
        auto_name: req.auto_name,
        name_config,
        files,
        file_paths,
        system: req.system.trim().to_string(),
        prompts,
        think,
        max_out: req.max_out,
        cache: spec.prompt_cache_applies(req.mode).then_some(req.cache),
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
        created: ZonedDateTime::now()
            .strftime("%Y-%m-%dT%H:%M:%S")
            .to_string(),
        status: JobStatus::Submitting,
        provider_state: None,
        api_model: None,
        container_id: None,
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
            auto_name: false,
            name_model: String::new(),
            name_think: String::new(),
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

        let mut bg_req = base_req();
        bg_req.mode = ExecutionMode::Background;
        bg_req.cache = true;
        assert_eq!(prepare_start(bg_req).unwrap().cache, Some(true));

        let mut bg_off = base_req();
        bg_off.mode = ExecutionMode::Background;
        bg_off.cache = false;
        assert_eq!(prepare_start(bg_off).unwrap().cache, Some(false));

        let entry = placeholder_entry(&prepared);
        assert!(entry.name.starts_with("lokal/"));
        assert_eq!(entry.status, JobStatus::Submitting);
        assert_eq!(entry.prompts.len(), 2);
        assert_eq!(entry.created.len(), 19);
        assert!(jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S", &entry.created).is_ok());
        assert_eq!(
            crate::pricing::run_day(&entry.created),
            jiff::civil::Date::strptime("%Y-%m-%d", &entry.created[..10]).unwrap()
        );
        let md = crate::export::job_markdown(&crate::pricing::PriceBook::built_in(), &entry);
        let expected_date = jiff::civil::Date::strptime("%Y-%m-%d", &entry.created[..10])
            .unwrap()
            .strftime("%d.%m.%Y")
            .to_string();
        assert!(
            md.contains(&format!(
                "- **Gestartet:** {expected_date}, {}",
                &entry.created[11..16]
            )),
            "Unerwarteter Markdown-Export:\n{md}"
        );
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

    #[test]
    fn tracks_typed_label_and_applies_auto_name_defaults() {
        let mut typed = base_req();
        typed.auto_name = true;
        let prepared_typed = prepare_start(typed).unwrap();
        assert!(prepared_typed.label_was_typed);
        assert!(prepared_typed.auto_name);
        assert_eq!(prepared_typed.name_config.model, "gemini-3.5-flash-lite");
        assert_eq!(prepared_typed.name_config.thinking_level, "medium");

        let mut empty = base_req();
        empty.label = "   ".to_string();
        empty.auto_name = true;
        empty.name_model = "  gemini-3.8-flash ".to_string();
        empty.name_think = "low".to_string();
        let prepared_empty = prepare_start(empty).unwrap();
        assert!(!prepared_empty.label_was_typed);
        assert!(prepared_empty.label.starts_with("gemini-"));
        assert_eq!(prepared_empty.name_config.model, "gemini-3.8-flash");
        assert_eq!(prepared_empty.name_config.thinking_level, "low");
    }
}
