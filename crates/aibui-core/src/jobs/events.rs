//! Ereignis-Typen und Senke für Live-Updates an die Oberfläche (Tauri-Events).

use serde::{Deserialize, Serialize};

use crate::provider::{ExecutionMode, Provider};
use crate::records::JobStatus;

/// Ereignis aus der Job-Verarbeitung für die UI (serialisiert als JSON-Tag `kind`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobEvent {
    /// Fortschrittsschritt während Datei-Upload oder Submission.
    Progress { name: String, step: String },
    /// Job wurde angelegt, ersetzt (`previous_name` gesetzt) oder aktualisiert.
    Updated {
        name: String,
        previous_name: Option<String>,
        status: JobStatus,
    },
    /// Fehler bei einer Statusabfrage; `gave_up` ist `true`, wenn das Auto-Polling stoppte.
    PollError {
        name: String,
        errors: u32,
        gave_up: bool,
        message: String,
    },
    /// Ergebnis der automatischen Namensvergabe beim Start (erzeugt oder Warnung mit Rückfall).
    LabelChosen {
        name: String,
        previous_name: Option<String>,
        label: String,
        generated: bool,
        warning: Option<String>,
    },
    /// Job wurde aus dem lokalen Verlauf entfernt.
    Removed { name: String },
    /// Erfolgreiche Statusabfrage (auch ohne Änderung) – Grundlage für „zuletzt geprüft“.
    Polled {
        name: String,
        status: JobStatus,
        provider_state: String,
    },
    /// Laufender Batch- oder Hintergrund-Job hat einen Endzustand erreicht (`running` → Endzustand).
    Finished {
        name: String,
        label: String,
        provider: Provider,
        mode: ExecutionMode,
        status: JobStatus,
    },
}

/// Senke für [`JobEvent`]-Meldungen (in Tauri: `AppHandle::emit`, in Tests: Sammler).
pub trait JobEventSink: Send + Sync {
    fn emit(&self, event: JobEvent);
}

/// Leere Senke für Tests oder Umgebungen ohne Listener.
#[derive(Debug, Default)]
pub struct NoopEventSink;

impl JobEventSink for NoopEventSink {
    fn emit(&self, _event: JobEvent) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polled_event_serializes_with_snake_case_kind_and_status() {
        let event = JobEvent::Polled {
            name: "batches/x".to_string(),
            status: JobStatus::Running,
            provider_state: "JOB_STATE_RUNNING".to_string(),
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["kind"], "polled");
        assert_eq!(json["status"], "running");
        assert_eq!(json["provider_state"], "JOB_STATE_RUNNING");
    }

    #[test]
    fn finished_event_serializes_with_snake_case_fields() {
        let event = JobEvent::Finished {
            name: "batches/done-1".to_string(),
            label: "Analyse Q4".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Background,
            status: JobStatus::Succeeded,
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["kind"], "finished");
        assert_eq!(json["name"], "batches/done-1");
        assert_eq!(json["label"], "Analyse Q4");
        assert_eq!(json["provider"], "gemini");
        assert_eq!(json["mode"], "background");
        assert_eq!(json["status"], "succeeded");
    }
}
