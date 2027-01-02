//! Domänentypen für gespeicherte Jobs, Ergebniszeilen, Token-Nutzung und Artefakte.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::provider::{ExecutionMode, Provider, provider_spec};

/// Normalisierter Zustand eines Laufs (anbieterunabhängig für UI & Filter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Submitting,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Expired,
    /// Älterer synchroner Eintrag aus `ai-batch-ui` (nur les-/löschbar).
    LegacySync,
    Unknown,
}

const DB_STATUS_MAP: &[(&str, JobStatus)] = &[
    ("submitting", JobStatus::Submitting),
    ("running", JobStatus::Running),
    ("succeeded", JobStatus::Succeeded),
    ("failed", JobStatus::Failed),
    ("cancelled", JobStatus::Cancelled),
    ("expired", JobStatus::Expired),
    ("legacy_sync", JobStatus::LegacySync),
];

const PROVIDER_STATE_MAP: &[(&str, JobStatus)] = &[
    ("job_state_succeeded", JobStatus::Succeeded),
    ("batch_state_succeeded", JobStatus::Succeeded),
    ("completed", JobStatus::Succeeded),
    ("ended", JobStatus::Succeeded),
    ("succeeded", JobStatus::Succeeded),
    ("job_state_failed", JobStatus::Failed),
    ("batch_state_failed", JobStatus::Failed),
    ("failed", JobStatus::Failed),
    ("job_state_cancelled", JobStatus::Cancelled),
    ("batch_state_cancelled", JobStatus::Cancelled),
    ("cancelled", JobStatus::Cancelled),
    ("canceled", JobStatus::Cancelled),
    ("job_state_expired", JobStatus::Expired),
    ("batch_state_expired", JobStatus::Expired),
    ("expired", JobStatus::Expired),
    ("job_state_pending", JobStatus::Running),
    ("batch_state_pending", JobStatus::Running),
    ("job_state_running", JobStatus::Running),
    ("batch_state_running", JobStatus::Running),
    ("in_progress", JobStatus::Running),
    ("queued", JobStatus::Running),
    ("validating", JobStatus::Running),
    ("finalizing", JobStatus::Running),
    ("canceling", JobStatus::Running),
];

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        DB_STATUS_MAP
            .iter()
            .find(|(_, status)| *status == self)
            .map_or("unknown", |(key, _)| *key)
    }

    pub fn from_db_str(value: &str) -> Self {
        DB_STATUS_MAP
            .iter()
            .find(|(key, _)| *key == value)
            .map_or(JobStatus::Unknown, |(_, status)| *status)
    }

    /// Liefert `true`, wenn der Job einen abgeschlossenen Endzustand erreicht hat.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Expired
        )
    }

    /// Leitet den normalisierten Status aus dem rohen Anbieter-Status ab.
    pub fn from_provider_state(state: Option<&str>, is_legacy_sync: bool) -> Self {
        if is_legacy_sync {
            return JobStatus::LegacySync;
        }
        let Some(raw) = state else {
            return JobStatus::Running;
        };
        let normalized = raw.trim().to_ascii_lowercase();
        PROVIDER_STATE_MAP
            .iter()
            .find(|(key, _)| *key == normalized.as_str())
            .map_or(JobStatus::Unknown, |(_, status)| *status)
    }
}

/// Token-Zahlen einer Ergebniszeile plus optionale Rohdaten des Anbieters.
///
/// `raw` enthält unveränderte Provider-Metadaten (z. B. Claude `cache_creation`
/// für die 5m/1h-Cache-Schreibkosten).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input: u64,
    pub cached: u64,
    pub thinking: u64,
    pub output: u64,
    #[serde(default)]
    pub tool: u64,
    #[serde(default)]
    pub raw: serde_json::Value,
}

impl TokenUsage {
    pub fn has_billable_tokens(&self) -> bool {
        self.input > 0 || self.tool > 0 || self.thinking > 0 || self.output > 0
    }
}

/// Eine vom Modell erzeugte Datei (Bild, PDF, Office-Dokument, Diagramm).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowFile {
    pub id: String,
    pub name: Option<String>,
    pub path: Option<String>,
    pub size: Option<u64>,
    pub error: Option<String>,
}

/// Eine einzelne Prompt-Antwort-Zeile innerhalb eines Jobs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobRow {
    pub key: String,
    pub prompt: String,
    pub text: String,
    #[serde(default)]
    pub thinking: Option<String>,
    pub model: String,
    pub finish: String,
    pub usage: TokenUsage,
    pub error: Option<serde_json::Value>,
    #[serde(default)]
    pub secs: Option<u64>,
    #[serde(default)]
    pub files: Vec<RowFile>,
    /// Unveränderte Antwortschritte (`thought`, `model_output`, Code-Ausführung) der
    /// Gemini Interactions API für die nächste Live-Chat-Runde; nicht Teil der IPC-Daten.
    #[serde(default, skip_serializing)]
    pub replay_steps: Vec<serde_json::Value>,
}

/// Vollständiger Verlaufseintrag (Job) in SQLite und Tauri-IPC.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobEntry {
    pub name: String,
    pub provider: Provider,
    pub mode: ExecutionMode,
    pub label: String,
    pub model: String,
    pub files: Vec<String>,
    #[serde(default)]
    pub file_paths: Vec<String>,
    pub prompts: BTreeMap<String, String>,
    pub system: String,
    pub think: String,
    pub max_out: u32,
    pub cache: Option<bool>,
    pub code: Option<bool>,
    pub interactions: Option<BTreeMap<String, String>>,
    pub description: Option<String>,
    pub created: String,
    pub status: JobStatus,
    pub provider_state: Option<String>,
    pub api_model: Option<String>,
    #[serde(default)]
    pub container_id: Option<String>,
    pub error: Option<serde_json::Value>,
    #[serde(default)]
    pub rows: Vec<JobRow>,
}

/// Hinweis unter einer Antwort, die nicht regulär mit `STOP` endete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FinishNotice {
    pub warning: String,
    pub hint: Option<String>,
}

/// Kanonischer Schlüssel einer Einzelanfrage (`prompt-1`, `prompt-2`, …).
pub fn prompt_key(index_one_based: usize) -> String {
    format!("prompt-{index_one_based}")
}

/// Ordnet einer Prompt-Liste die kanonischen Schlüssel `prompt-1..prompt-N` zu.
pub fn keyed_prompts(prompts: &[String]) -> BTreeMap<String, String> {
    prompts
        .iter()
        .enumerate()
        .map(|(idx, prompt)| (prompt_key(idx + 1), prompt.clone()))
        .collect()
}

/// Extrahiert die Nummer am Ende eines Prompt-Schlüssels (`prompt-12` → `12`, sonst `0`).
pub fn prompt_key_number(key: &str) -> u64 {
    key.rsplit('-')
        .next()
        .and_then(|suffix| suffix.parse::<u64>().ok())
        .unwrap_or(0)
}

/// Sortiert Ergebniszeilen stabil nach der Nummer im Schlüssel (`prompt-1`, `prompt-2`, …, `prompt-10`).
pub fn sort_rows(rows: &mut [JobRow]) {
    rows.sort_by_key(|row| prompt_key_number(&row.key));
}

/// Liefert die Prompt-Texte einer Map in numerischer Reihenfolge (`prompt-1`, `prompt-2`, …).
pub fn ordered_prompts(prompts: &BTreeMap<String, String>) -> Vec<String> {
    let mut items: Vec<_> = prompts.iter().collect();
    items.sort_by_key(|(key, _)| prompt_key_number(key));
    items.into_iter().map(|(_, text)| text.clone()).collect()
}

fn format_thousands_de(value: u32) -> String {
    let digits = value.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

const IGNORED_FINISH_REASONS: &[&str] = &["", "STOP", "unbekannt"];

fn max_tokens_hint(provider: Provider, mode: ExecutionMode) -> Option<String> {
    let spec = provider_spec(provider);
    (mode == ExecutionMode::Batch && spec.has_background).then(|| {
        format!(
            "Ein {}-Batch ist auf {} Ausgabe-Token begrenzt. Mehr geht im Modus „Hintergrund“ (Long Decode). „Eingaben übernehmen“ holt Prompts und Einstellungen ins Formular.",
            spec.display_name,
            format_thousands_de(spec.max_output_tokens_batch)
        )
    })
}

/// Liefert Warnung und optionalen Ausweg-Hinweis für nicht-reguläre Abschlussgründe.
pub fn finish_notice(
    finish: &str,
    provider: Provider,
    mode: ExecutionMode,
) -> Option<FinishNotice> {
    let trimmed = finish.trim();
    if IGNORED_FINISH_REASONS.contains(&trimmed) {
        return None;
    }
    match trimmed {
        "MAX_TOKENS" => Some(FinishNotice {
            warning: "Abgeschnitten: Denk- und Ausgabe-Token haben das Limit erreicht.".to_string(),
            hint: max_tokens_hint(provider, mode),
        }),
        "CANCELLED" => Some(FinishNotice {
            warning: "Die Antwort wurde abgebrochen und enthält den Stand bis zum Abbruch."
                .to_string(),
            hint: None,
        }),
        "PAUSE_TURN" => Some(FinishNotice {
            warning: "Claude hat eine längere Werkzeug-Ausführung nach dem Fortsetzungslimit pausiert (pause_turn)."
                .to_string(),
            hint: Some(
                "Der Sandbox-Container bleibt für diese Sitzung gespeichert – sende eine kurze Nachricht (z. B. „Bitte fortfahren“), um im selben Container weiterzuarbeiten."
                    .to_string(),
            ),
        }),
        other => Some(FinishNotice {
            warning: format!(
                "Die Antwort endete mit dem Grund „{other}“ und ist möglicherweise unvollständig."
            ),
            hint: None,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_batch_state_prefixes_to_job_status() {
        assert_eq!(
            JobStatus::from_provider_state(Some("BATCH_STATE_SUCCEEDED"), false),
            JobStatus::Succeeded
        );
        assert_eq!(
            JobStatus::from_provider_state(Some("BATCH_STATE_FAILED"), false),
            JobStatus::Failed
        );
        assert_eq!(
            JobStatus::from_provider_state(Some("BATCH_STATE_CANCELLED"), false),
            JobStatus::Cancelled
        );
        assert_eq!(
            JobStatus::from_provider_state(Some("BATCH_STATE_EXPIRED"), false),
            JobStatus::Expired
        );
        assert_eq!(
            JobStatus::from_provider_state(Some("BATCH_STATE_PENDING"), false),
            JobStatus::Running
        );
        assert_eq!(
            JobStatus::from_provider_state(Some("BATCH_STATE_RUNNING"), false),
            JobStatus::Running
        );
    }

    #[test]
    fn sorts_rows_numerically_with_unnumbered_first() {
        let make = |key: &str| JobRow {
            key: key.to_string(),
            prompt: String::new(),
            text: String::new(),
            thinking: None,
            model: String::new(),
            finish: "STOP".to_string(),
            usage: TokenUsage::default(),
            error: None,
            secs: None,
            files: Vec::new(),
            replay_steps: Vec::new(),
        };
        let mut rows = vec![
            make("prompt-10"),
            make("prompt-2"),
            make("sonderfall"),
            make("prompt-1"),
        ];
        sort_rows(&mut rows);
        let keys: Vec<&str> = rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(
            keys,
            vec!["sonderfall", "prompt-1", "prompt-2", "prompt-10"]
        );
    }

    #[test]
    fn ordered_prompts_sorts_numerically() {
        let prompts = BTreeMap::from([
            ("prompt-10".to_string(), "Zehn".to_string()),
            ("prompt-2".to_string(), "Zwei".to_string()),
            ("prompt-1".to_string(), "Eins".to_string()),
        ]);
        assert_eq!(ordered_prompts(&prompts), vec!["Eins", "Zwei", "Zehn"]);
    }

    #[test]
    fn finish_notice_points_gemini_batch_max_tokens_to_background() {
        let notice = finish_notice("MAX_TOKENS", Provider::Gemini, ExecutionMode::Batch)
            .expect("Hinweis erwartet");
        assert!(notice.warning.contains("Abgeschnitten"));
        let hint = notice.hint.expect("Hintergrund-Hinweis erwartet");
        assert!(hint.contains("32.768"));
        assert!(hint.contains("Hintergrund"));

        let bg = finish_notice("MAX_TOKENS", Provider::Gemini, ExecutionMode::Background)
            .expect("Warnung erwartet");
        assert!(bg.hint.is_none());

        let openai = finish_notice("MAX_TOKENS", Provider::OpenAi, ExecutionMode::Batch)
            .expect("Warnung erwartet");
        assert!(openai.hint.is_none());

        let safety = finish_notice("SAFETY", Provider::Gemini, ExecutionMode::Batch)
            .expect("Warnung erwartet");
        assert!(safety.warning.contains("SAFETY"));
        assert!(safety.hint.is_none());

        let cancelled = finish_notice("CANCELLED", Provider::Gemini, ExecutionMode::LiveChat)
            .expect("Abbruch-Warnung erwartet");
        assert!(cancelled.warning.contains("abgebrochen"));
        assert!(cancelled.hint.is_none());

        assert!(finish_notice("STOP", Provider::Gemini, ExecutionMode::Batch).is_none());
        assert!(finish_notice("unbekannt", Provider::Gemini, ExecutionMode::Batch).is_none());

        let paused = finish_notice("PAUSE_TURN", Provider::Claude, ExecutionMode::LiveChat)
            .expect("PAUSE_TURN-Warnung erwartet");
        assert!(paused.warning.contains("pause_turn"));
        assert!(
            paused
                .hint
                .as_deref()
                .is_some_and(|h| h.contains("Sandbox-Container"))
        );
    }

    #[test]
    fn job_entry_deserializes_without_container_id_field() {
        let json = r#"{
            "name": "live/alt",
            "provider": "claude",
            "mode": "live_chat",
            "label": "Alt",
            "model": "claude-sonnet-5-5",
            "files": [],
            "prompts": {},
            "system": "",
            "think": "Standard",
            "max_out": 4096,
            "cache": false,
            "code": true,
            "interactions": null,
            "description": null,
            "created": "2026-12-25T10:00:00",
            "status": "succeeded",
            "provider_state": "completed",
            "api_model": null,
            "error": null
        }"#;
        let entry: JobEntry = serde_json::from_str(json).expect("JobEntry ohne container_id");
        assert_eq!(entry.container_id, None);
    }

    #[test]
    fn job_row_deserializes_without_thinking_field() {
        let json = r#"{
            "key": "prompt-1",
            "prompt": "Hallo",
            "text": "Hi",
            "model": "gemini-4-carbon",
            "finish": "STOP",
            "usage": { "input": 1, "cached": 0, "thinking": 0, "output": 2, "tool": 0 },
            "error": null
        }"#;
        let row: JobRow = serde_json::from_str(json).expect("JobRow ohne thinking muss parsen");
        assert_eq!(row.thinking, None);
    }

    #[test]
    fn is_terminal_matches_only_finished_job_statuses() {
        for status in [
            JobStatus::Succeeded,
            JobStatus::Failed,
            JobStatus::Cancelled,
            JobStatus::Expired,
        ] {
            assert!(status.is_terminal(), "{status:?} sollte terminal sein");
        }
        for status in [
            JobStatus::Submitting,
            JobStatus::Running,
            JobStatus::LegacySync,
            JobStatus::Unknown,
        ] {
            assert!(
                !status.is_terminal(),
                "{status:?} sollte nicht terminal sein"
            );
        }
    }
}
