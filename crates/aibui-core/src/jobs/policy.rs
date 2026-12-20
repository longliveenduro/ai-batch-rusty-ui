//! Abfrageintervall und Fehlerpolitik beim automatischen Job-Polling.
//!
//! Portiert die reinen Entscheidungen aus `ai-batch-ui/src/aibui/polling.py`.

use std::time::Duration;

use crate::CoreError;

/// Abstand zwischen zwei automatischen Statusabfragen laufender Jobs.
pub const POLL_INTERVAL: Duration = Duration::from_secs(10);

/// Nach so vielen aufeinanderfolgenden Fehlern stoppt die automatische Prüfung.
pub const MAX_POLL_ERRORS: u32 = 3;

/// Endgültige HTTP-Fehlercodes: Wiederholen hilft nicht (Job fehlt oder kein Zugriff).
const FATAL_HTTP_CODES: &[u16] = &[403, 404];

/// Entscheidung nach einer einzelnen Statusabfrage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollAction {
    /// Abfrage gelungen; Fehlerzähler wird zurückgesetzt.
    Continue,
    /// Vorübergehender Fehler; anzeigen, automatische Prüfung läuft weiter.
    Report,
    /// Endgültiger Fehler oder Limit erreicht; automatische Prüfung stoppt.
    GiveUp,
}

/// Ergebnis einer Abfragebewertung samt neuem Fehlerzähler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollOutcome {
    pub action: PollAction,
    pub errors: u32,
}

/// `true`, wenn der Fehler endgültig ist (HTTP 403 oder 404).
pub fn is_fatal_poll_error(error: &CoreError) -> bool {
    error
        .http_status()
        .is_some_and(|code| FATAL_HTTP_CODES.contains(&code))
}

/// Entscheidet anhand des bisherigen Fehlerzählers und des Fehlers über das weitere Vorgehen.
pub fn poll_outcome(errors: u32, error: Option<&CoreError>) -> PollOutcome {
    let Some(err) = error else {
        return PollOutcome {
            action: PollAction::Continue,
            errors: 0,
        };
    };
    if is_fatal_poll_error(err) {
        return PollOutcome {
            action: PollAction::GiveUp,
            errors: MAX_POLL_ERRORS,
        };
    }
    let next = errors.saturating_add(1);
    let action = if next >= MAX_POLL_ERRORS {
        PollAction::GiveUp
    } else {
        PollAction::Report
    };
    PollOutcome {
        action,
        errors: next,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gemini::transport::GeminiApiError;

    #[test]
    fn success_resets_error_counter() {
        assert_eq!(
            poll_outcome(2, None),
            PollOutcome {
                action: PollAction::Continue,
                errors: 0
            }
        );
    }

    #[test]
    fn transient_errors_give_up_on_third_failure() {
        let transient = CoreError::Http("Timeout".to_string());
        assert_eq!(
            poll_outcome(0, Some(&transient)),
            PollOutcome {
                action: PollAction::Report,
                errors: 1
            }
        );
        assert_eq!(
            poll_outcome(1, Some(&transient)),
            PollOutcome {
                action: PollAction::Report,
                errors: 2
            }
        );
        assert_eq!(
            poll_outcome(2, Some(&transient)),
            PollOutcome {
                action: PollAction::GiveUp,
                errors: 3
            }
        );
    }

    #[test]
    fn fatal_http_403_and_404_stop_immediately() {
        let not_found: CoreError = GeminiApiError::http_status(404, "nicht gefunden").into();
        let forbidden: CoreError = GeminiApiError::http_status(403, "kein Zugriff").into();
        let server_err: CoreError = GeminiApiError::http_status(500, "Serverfehler").into();

        assert!(is_fatal_poll_error(&not_found));
        assert!(is_fatal_poll_error(&forbidden));
        assert!(!is_fatal_poll_error(&server_err));

        assert_eq!(
            poll_outcome(0, Some(&not_found)),
            PollOutcome {
                action: PollAction::GiveUp,
                errors: MAX_POLL_ERRORS
            }
        );
        assert_eq!(
            poll_outcome(0, Some(&forbidden)),
            PollOutcome {
                action: PollAction::GiveUp,
                errors: MAX_POLL_ERRORS
            }
        );
    }
}
