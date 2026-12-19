//! Domänentypen für gespeicherte Jobs, Ergebniszeilen, Token-Nutzung und Artefakte.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::provider::{ExecutionMode, Provider};

/// Normalisierter Zustand eines Laufs (anbieterunabhängig für UI & Filter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Expired,
    /// Älterer synchroner Eintrag aus `ai-batch-ui` (nur les-/löschbar).
    LegacySync,
    Unknown,
}

impl JobStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            JobStatus::Running => "running",
            JobStatus::Succeeded => "succeeded",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
            JobStatus::Expired => "expired",
            JobStatus::LegacySync => "legacy_sync",
            JobStatus::Unknown => "unknown",
        }
    }

    pub fn from_db_str(value: &str) -> Self {
        match value {
            "running" => JobStatus::Running,
            "succeeded" => JobStatus::Succeeded,
            "failed" => JobStatus::Failed,
            "cancelled" => JobStatus::Cancelled,
            "expired" => JobStatus::Expired,
            "legacy_sync" => JobStatus::LegacySync,
            _ => JobStatus::Unknown,
        }
    }

    /// Leitet den normalisierten Status aus dem rohen Anbieter-Status ab.
    pub fn from_provider_state(state: Option<&str>, is_legacy_sync: bool) -> Self {
        if is_legacy_sync {
            return JobStatus::LegacySync;
        }
        let Some(raw) = state else {
            return JobStatus::Running;
        };
        match raw.trim().to_ascii_lowercase().as_str() {
            "job_state_succeeded" | "completed" | "ended" | "succeeded" => JobStatus::Succeeded,
            "job_state_failed" | "failed" => JobStatus::Failed,
            "job_state_cancelled" | "cancelled" | "canceled" => JobStatus::Cancelled,
            "job_state_expired" | "expired" => JobStatus::Expired,
            "job_state_pending" | "job_state_running" | "in_progress" | "queued" | "validating"
            | "finalizing" | "canceling" => JobStatus::Running,
            _ => JobStatus::Unknown,
        }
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
    pub model: String,
    pub finish: String,
    pub usage: TokenUsage,
    pub error: Option<serde_json::Value>,
    #[serde(default)]
    pub secs: Option<u64>,
    #[serde(default)]
    pub files: Vec<RowFile>,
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
    pub error: Option<serde_json::Value>,
    #[serde(default)]
    pub rows: Vec<JobRow>,
}
