//! Übernahme früherer Eingaben („Eingaben übernehmen“ & „Gespräch fortsetzen“).
//!
//! Portiert die Formular-Helfer aus `ai-batch-ui/src/aibui/forms.py`. Vorhandene
//! lokale Dateien werden automatisch wieder angehängt; fehlende Dateien und
//! Legacy-Einträge ohne gespeicherte Pfade erhalten einen klaren Hinweis.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::jobs::start::max_output_cap;
use crate::provider::{ExecutionMode, Provider, provider_spec};
use crate::records::{JobEntry, JobStatus, prompt_key_number};
use crate::talk::{TALK_NEW, conversation_text, history_turns};

/// Untergrenze für `max_out` beim Zurückladen ins Formular.
pub const MIN_OUTPUT_TOKENS: u32 = 256;

/// Wiederhergestellte Formularwerte inkl. Hinweis für den Tab „Neue Anfrage“.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReusedInputs {
    pub provider: Provider,
    pub mode: ExecutionMode,
    pub model: String,
    pub think: String,
    pub system: String,
    pub prompts_text: String,
    pub max_out: u32,
    pub cache: bool,
    pub code: bool,
    pub file_paths: Vec<String>,
    pub missing_files: Vec<String>,
    pub note: String,
}

fn sorted_prompts_text(entry: &JobEntry) -> String {
    let mut items: Vec<_> = entry.prompts.iter().collect();
    items.sort_by_key(|(key, _)| prompt_key_number(key));
    items
        .into_iter()
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n---\n")
}

fn partition_files(entry: &JobEntry, exists: impl Fn(&Path) -> bool) -> (Vec<String>, Vec<String>) {
    if entry.file_paths.is_empty() {
        return (Vec::new(), entry.files.clone());
    }
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (idx, path_str) in entry.file_paths.iter().enumerate() {
        if exists(Path::new(path_str)) {
            found.push(path_str.clone());
        } else {
            let label = entry
                .files
                .get(idx)
                .cloned()
                .unwrap_or_else(|| path_str.clone());
            missing.push(label);
        }
    }
    (found, missing)
}

fn append_reuse_notes(note: &mut String, legacy_to_bg: bool, missing_files: &[String]) {
    if legacy_to_bg {
        note.push_str(
            " Den synchronen Modus gibt es nicht mehr: Die Eingaben stehen im Modus „Hintergrund“ bereit, jeder Prompt läuft dort für sich.",
        );
    }
    if !missing_files.is_empty() {
        note.push_str(&format!(
            " Bitte die Dateien erneut anhängen: {}. Bereits hochgeladene Dateien werden wiederverwendet.",
            missing_files.join(", ")
        ));
    }
}

fn build_reused_inputs(
    entry: &JobEntry,
    prompts_text: String,
    mut note: String,
    exists: impl Fn(&Path) -> bool,
) -> ReusedInputs {
    let spec = provider_spec(entry.provider);
    let legacy_to_bg = entry.status == JobStatus::LegacySync && spec.has_background;
    let mode = if legacy_to_bg {
        ExecutionMode::Background
    } else {
        entry.mode
    };
    let cap = max_output_cap(&spec, mode);
    let max_out = if entry.max_out == 0 {
        cap.min(32_768)
    } else {
        entry.max_out.clamp(MIN_OUTPUT_TOKENS, cap)
    };
    let think = Some(entry.think.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Standard")
        .to_string();
    let (file_paths, missing_files) = partition_files(entry, exists);
    append_reuse_notes(&mut note, legacy_to_bg, &missing_files);

    ReusedInputs {
        provider: entry.provider,
        mode,
        model: entry.model.clone(),
        think,
        system: entry.system.clone(),
        prompts_text,
        max_out,
        cache: entry.cache.unwrap_or(false),
        code: entry.code.unwrap_or(false),
        file_paths,
        missing_files,
        note,
    }
}

/// Übernimmt Prompts, Einstellungen und noch vorhandene Dateien eines Jobs ins Formular.
pub fn reuse_inputs(entry: &JobEntry, exists: impl Fn(&Path) -> bool) -> ReusedInputs {
    let note = format!("Eingaben aus „{}“ übernommen.", entry.label);
    build_reused_inputs(entry, sorted_prompts_text(entry), note, exists)
}

/// Übernimmt den Gesprächsverlauf bis einschließlich `row_key` als Prompt-Vorlage ins Formular.
pub fn continue_conversation(
    entry: &JobEntry,
    row_key: &str,
    exists: impl Fn(&Path) -> bool,
) -> Option<ReusedInputs> {
    let turns = history_turns(entry, row_key)?;
    let note = format!(
        "Gespräch aus „{}“ fortgesetzt: {} Runde(n) Verlauf stehen im Prompt. Schreibe deinen neuen Prompt unter „{TALK_NEW}“.",
        entry.label,
        turns.len()
    );
    let prompts_text = conversation_text(&turns, "");
    Some(build_reused_inputs(entry, prompts_text, note, exists))
}
