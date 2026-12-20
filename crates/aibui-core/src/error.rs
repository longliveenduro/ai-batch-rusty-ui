//! Zentrale Fehlerdefinition für `aibui-core`.

use std::sync::OnceLock;

use regex::Regex;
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

fn http_status_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bHTTP\s+(\d{3})\s*:").expect("gültige HTTP-Status-Regex"))
}

impl CoreError {
    /// Extrahiert einen HTTP-Statuscode (z. B. `403`, `404`), falls im Fehlertext enthalten.
    pub fn http_status(&self) -> Option<u16> {
        let message = match self {
            CoreError::Provider { message, .. } | CoreError::Http(message) => message.as_str(),
            _ => return None,
        };
        http_status_regex()
            .captures(message)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<u16>().ok())
    }
}

impl From<rusqlite::Error> for CoreError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Storage(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gemini::transport::GeminiApiError;

    #[test]
    fn extracts_http_status_from_provider_and_http_errors() {
        let from_gemini: CoreError =
            GeminiApiError::http_status(404, "Batch nicht gefunden").into();
        assert_eq!(from_gemini.http_status(), Some(404));

        let forbidden = CoreError::Provider {
            provider: "Gemini".to_string(),
            message: "HTTP 403: Zugriff verweigert".to_string(),
        };
        assert_eq!(forbidden.http_status(), Some(403));

        let http_err = CoreError::Http("Server antwortete mit HTTP 502: Bad Gateway".to_string());
        assert_eq!(http_err.http_status(), Some(502));

        let validation = CoreError::Validation("HTTP 404: nur Validierung".to_string());
        assert_eq!(validation.http_status(), None);

        let transport: CoreError = GeminiApiError::transport("Verbindung getrennt").into();
        assert_eq!(transport.http_status(), None);
    }
}
