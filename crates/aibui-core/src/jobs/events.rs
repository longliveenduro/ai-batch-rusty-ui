//! Ereignis-Typen und Senke für Live-Updates an die Oberfläche (Tauri-Events).

use serde::{Deserialize, Serialize};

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
