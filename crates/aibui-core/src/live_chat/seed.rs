//! Übernahme einer Batch- oder Hintergrund-Antwort in einen neuen Live-Chat-Entwurf.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::jobs::reuse::{MIN_OUTPUT_TOKENS, partition_files};
use crate::provider::{Provider, provider_spec};
use crate::records::JobEntry;
use crate::talk::history_turns;

/// Eine vorbereitete Gesprächsrunde aus einem bestehenden Job (wird erst beim Senden gespeichert).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveChatSeedTurn {
    pub prompt: String,
    pub text: String,
    #[serde(default)]
    pub thinking: Option<String>,
    pub model: String,
}

/// Vorbereiteter Live-Chat-Entwurf aus einer Antwortzeile („Aus Batch-Antwort Live-Chat starten“).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveChatSeed {
    pub provider: Provider,
    pub model: String,
    pub label: String,
    pub system: String,
    pub think: String,
    pub max_out: u32,
    #[serde(default)]
    pub cache: bool,
    #[serde(default)]
    pub code: bool,
    pub file_paths: Vec<String>,
    pub missing_files: Vec<String>,
    pub turns: Vec<LiveChatSeedTurn>,
    pub note: String,
}

fn seed_note(label: &str, turn_count: usize, missing_files: &[String]) -> String {
    let mut note = format!(
        "Live-Chat aus „{label}“ vorbereitet ({turn_count} Runde(n)). Schreibe deine nächste Nachricht – der Chat wird beim Senden gespeichert."
    );
    if !missing_files.is_empty() {
        note.push_str(&format!(
            " Bitte fehlende Dateien bei Bedarf erneut anhängen: {}.",
            missing_files.join(", ")
        ));
    }
    note
}

/// Baut einen ungespeicherten Live-Chat-Entwurf aus der Antwort `row_key` eines Jobs.
///
/// Ein bereits fortgesetztes Batch-Gespräch wird flach in einzelne Runden überführt.
/// Bei fehlender oder leerer Antwort wird `None` zurückgegeben.
pub fn live_chat_seed_from_job(
    entry: &JobEntry,
    row_key: &str,
    exists: impl Fn(&Path) -> bool,
) -> Option<LiveChatSeed> {
    let pairs = history_turns(entry, row_key)?;
    let row = entry.rows.iter().find(|r| r.key == row_key)?;
    let last_idx = pairs.len().saturating_sub(1);
    let turns: Vec<LiveChatSeedTurn> = pairs
        .into_iter()
        .enumerate()
        .map(|(idx, (prompt, text))| LiveChatSeedTurn {
            prompt,
            text,
            thinking: (idx == last_idx).then(|| row.thinking.clone()).flatten(),
            model: if row.model.trim().is_empty() {
                entry.model.clone()
            } else {
                row.model.clone()
            },
        })
        .collect();

    let spec = provider_spec(entry.provider);
    let cap = spec.max_output_tokens_batch;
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
    let note = seed_note(&entry.label, turns.len(), &missing_files);
    let label = if entry.label.trim().is_empty() {
        "Live-Chat".to_string()
    } else {
        format!("Chat: {}", entry.label.trim())
    };

    Some(LiveChatSeed {
        provider: entry.provider,
        model: entry.model.clone(),
        label,
        system: entry.system.clone(),
        think,
        max_out,
        cache: entry.cache.unwrap_or(false),
        code: entry.code.unwrap_or(false),
        file_paths,
        missing_files,
        turns,
        note,
    })
}
