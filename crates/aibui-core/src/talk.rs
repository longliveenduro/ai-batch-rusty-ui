//! Gesprächsverlauf als Text zum Fortsetzen eines Gesprächs („Gespräch fortsetzen“).
//!
//! Portiert die Logik aus `ai-batch-ui/src/aibui/talk.py`. Alle String-Operationen
//! sind UTF-8-sicher. Den älteren synchronen Gruppenmodus aus `ai-batch-ui` gibt es
//! hier nicht mehr: Jeder Prompt bildet eine eigene Runde (Gruppe = 1).

use std::sync::OnceLock;

use regex::{Captures, Regex};

use crate::naming::parse_conversation;
use crate::records::JobEntry;

/// Einleitungstext vor einem eingebetteten Gesprächsverlauf.
pub const TALK_INTRO: &str = "Unten steht der bisherige Verlauf unseres Gesprächs: meine früheren Prompts und deine Antworten dazu. Setze das Gespräch fort und beantworte meinen neuen Prompt am Ende. Der Verlauf ist nur Kontext, arbeite ihn nicht noch einmal ab.";

/// Startmarke des eingebetteten Gesprächsverlaufs.
pub const TALK_BEGIN: &str = "[Bisheriger Gesprächsverlauf]";

/// Endmarke des eingebetteten Gesprächsverlaufs.
pub const TALK_END: &str = "[Ende des bisherigen Gesprächsverlaufs]";

/// Marke unmittelbar vor dem neuen Prompt.
pub const TALK_NEW: &str = "[Mein neuer Prompt]";

/// Formatierung der Prompt-Marke einer Runde (1-basiert).
pub fn talk_mine(round: usize) -> String {
    format!("[Runde {round}: Mein Prompt]")
}

/// Formatierung der Antwort-Marke einer Runde (1-basiert).
pub fn talk_yours(round: usize) -> String {
    format!("[Runde {round}: Deine Antwort dazu]")
}

fn separator_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^\s*---\s*$").expect("gültige Trennzeilen-Regex"))
}

fn talk_safe_sep_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?m)^[^\S\n]*---[^\S\n]*$").expect("gültige Sep-Regex"))
}

/// Bereitet Text für einen eingebetteten Gesprächsverlauf vor (idempotent).
///
/// Zeilen nur aus `---` werden zu `***` (in Markdown dieselbe Trennlinie), und
/// Marken-Zeilen erhalten einen vorangestellten Backslash.
pub fn talk_safe(text: &str) -> String {
    let without_sep = talk_safe_sep_regex().replace_all(text.trim(), "***");
    crate::naming::talk_mark_regex()
        .replace_all(&without_sep, |caps: &Captures<'_>| {
            format!("\\{}", caps[0].trim())
        })
        .into_owned()
}

/// Formatiert frühere Runden `(Prompt, Antwort)` plus optionalen neuen Prompt.
pub fn conversation_text(turns: &[(String, String)], new_prompt: &str) -> String {
    let mut lines = vec![
        TALK_INTRO.to_string(),
        String::new(),
        TALK_BEGIN.to_string(),
    ];
    for (idx, (prompt, answer)) in turns.iter().enumerate() {
        let round = idx + 1;
        lines.push(String::new());
        lines.push(talk_mine(round));
        lines.push(talk_safe(prompt));
        lines.push(String::new());
        lines.push(talk_yours(round));
        lines.push(talk_safe(answer));
    }
    lines.push(String::new());
    lines.push(TALK_END.to_string());
    lines.push(String::new());
    lines.push(TALK_NEW.to_string());
    lines.push(new_prompt.to_string());
    lines.join("\n")
}

/// Teilt den Prompt-Editor-Text an Zeilen, die nur `---` enthalten.
pub fn split_prompts(raw: &str) -> Vec<String> {
    separator_regex()
        .split(raw)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// Liefert die 1-basierten Nummern aller Prompts mit Verlauf, aber fehlendem neuen Prompt.
pub fn unfinished_conversations(prompts: &[String]) -> Vec<usize> {
    prompts
        .iter()
        .enumerate()
        .filter_map(|(idx, prompt)| {
            let (turns, own) = parse_conversation(prompt);
            (!turns.is_empty() && own.is_empty()).then_some(idx + 1)
        })
        .collect()
}

/// Bildet den Gesprächsverlauf bis einschließlich `row_key` als `(Prompt, Antwort)`-Liste.
///
/// Ein bereits vorangestellter Verlauf wird flach davor eingereiht statt verschachtelt,
/// sodass das Gespräch bei jeder Fortsetzung um genau eine Runde wächst.
/// Bei fehlender oder leerer Antwort wird `None` zurückgegeben.
pub fn history_turns(entry: &JobEntry, row_key: &str) -> Option<Vec<(String, String)>> {
    let row = entry.rows.iter().find(|r| r.key == row_key)?;
    if row.text.trim().is_empty() {
        return None;
    }
    let prompt = if row.prompt.is_empty() {
        entry.prompts.get(row_key).cloned().unwrap_or_default()
    } else {
        row.prompt.clone()
    };
    let (mut earlier, own) = parse_conversation(&prompt);
    if earlier.is_empty() {
        return Some(vec![(prompt, row.text.clone())]);
    }
    earlier.push((own, row.text.clone()));
    Some(earlier)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::provider::{ExecutionMode, Provider};
    use crate::records::{JobRow, JobStatus, TokenUsage};

    fn sample_entry(prompt: &str, answer: &str) -> JobEntry {
        JobEntry {
            name: "batches/talk-1".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Batch,
            label: "Gespräch".to_string(),
            model: "gemini-4-carbon".to_string(),
            files: Vec::new(),
            file_paths: Vec::new(),
            prompts: BTreeMap::from([("prompt-1".to_string(), prompt.to_string())]),
            system: String::new(),
            think: "Standard".to_string(),
            max_out: 8192,
            cache: None,
            code: Some(false),
            interactions: None,
            description: None,
            created: "2026-12-20T10:00:00".to_string(),
            status: JobStatus::Succeeded,
            provider_state: Some("JOB_STATE_SUCCEEDED".to_string()),
            api_model: None,
            container_id: None,
            error: None,
            rows: vec![JobRow {
                key: "prompt-1".to_string(),
                prompt: prompt.to_string(),
                text: answer.to_string(),
                thinking: None,
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: None,
                files: Vec::new(),
                replay_steps: Vec::new(),
            }],
        }
    }

    #[test]
    fn talk_safe_is_idempotent_and_escapes_markers_and_separators() {
        let raw = "  ---  \nText\n  [Mein neuer Prompt]  \n[Runde 2: Mein Prompt]";
        let once = talk_safe(raw);
        assert!(once.contains("***"));
        assert!(!once.contains("\n---\n"));
        assert!(once.contains("\\[Mein neuer Prompt]"));
        assert!(once.contains("\\[Runde 2: Mein Prompt]"));
        assert_eq!(talk_safe(&once), once);
    }

    #[test]
    fn conversation_text_roundtrips_and_grows_by_one_turn_each_time() {
        let entry1 = sample_entry("Erste Frage", "Erste Antwort");
        let turns1 = history_turns(&entry1, "prompt-1").expect("Runde 1 muss vorhanden sein");
        assert_eq!(turns1.len(), 1);

        let prompt2 = conversation_text(&turns1, "Zweite Frage");
        let (parsed, own) = parse_conversation(&prompt2);
        assert_eq!(parsed, turns1);
        assert_eq!(own, "Zweite Frage");

        let entry2 = sample_entry(&prompt2, "Zweite Antwort");
        let turns2 = history_turns(&entry2, "prompt-1").expect("Runde 2 muss vorhanden sein");
        assert_eq!(turns2.len(), 2);
        assert_eq!(
            turns2[0],
            ("Erste Frage".to_string(), "Erste Antwort".to_string())
        );
        assert_eq!(
            turns2[1],
            ("Zweite Frage".to_string(), "Zweite Antwort".to_string())
        );
    }

    #[test]
    fn history_turns_rejects_missing_or_empty_answer() {
        let entry = sample_entry("Frage", "   ");
        assert!(history_turns(&entry, "prompt-1").is_none());
        assert!(history_turns(&entry, "prompt-99").is_none());
    }

    #[test]
    fn splits_prompts_and_detects_unfinished_conversations() {
        let turns = vec![("A".to_string(), "B".to_string())];
        let unfinished = conversation_text(&turns, "  ");
        let raw = format!("  Normaler Prompt  \n  ---  \n\n---\n{unfinished}");
        let prompts = split_prompts(&raw);
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts[0], "Normaler Prompt");
        assert_eq!(unfinished_conversations(&prompts), vec![2]);
    }
}
