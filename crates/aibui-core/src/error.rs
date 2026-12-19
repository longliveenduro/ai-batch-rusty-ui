//! Zentrale Fehlerdefinition für `aibui-core`.

use thiserror::Error;

/// Fehler der Fachlogik mit verständlichen deutschen Meldungen.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("Speicherfehler (SQLite): {0}")]
    Storage(String),

    #[error("Dateisystemfehler: {0}")]
    Io(#[from] std::io::Error),

    #[error("Schlüsselbund-Fehler: {0}")]
    Secret(String),

    #[error("Fehler beim Lesen der Preisdatei: {0}")]
    PriceFile(String),

    #[error("Importfehler (batch_jobs.json): {0}")]
    Import(String),

    #[error("Ungültige Eingabe: {0}")]
    Validation(String),

    #[error("Anbieterfehler ({provider}): {message}")]
    Provider { provider: String, message: String },

    #[error("Netzwerk-/HTTP-Fehler: {0}")]
    Http(String),
}

impl From<rusqlite::Error> for CoreError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Storage(err.to_string())
    }
}
