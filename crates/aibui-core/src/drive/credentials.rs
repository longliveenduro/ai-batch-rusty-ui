//! OAuth2-Client-Konfiguration (`credentials.json`) und gespeicherte Tokens für Google Drive.
//!
//! Das Dateiformat ist vollständig kompatibel zu `conf/credentials.json` aus `ai-batch-ui`
//! (`{"installed": { ... }}`). Geheimnisse werden in `Debug`-Ausgaben strikt maskiert.

use std::fmt;
use std::path::Path;

use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::artifacts::write_file_atomic;

/// Standard-Autorisierungs-Endpunkt von Google OAuth 2.0.
pub const DEFAULT_GOOGLE_AUTH_URI: &str = "https://accounts.google.com/o/oauth2/v2/auth";

/// Standard-Token-Endpunkt von Google OAuth 2.0.
pub const DEFAULT_GOOGLE_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";

/// Eng begrenzter Lese-Scope für Google Drive (wie in `ai-batch-ui`).
pub const DRIVE_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/drive.readonly";

/// Sicherheitspuffer vor Ablauf des Access-Tokens (60 Sekunden).
const ACCESS_TOKEN_SKEW_SECS: i64 = 60;

/// Kurzanleitung zur Einrichtung von `credentials.json` in deutschen Fehlermeldungen.
pub const CREDENTIALS_SETUP_HINT: &str = "In der Google Cloud Console die Drive API aktivieren, \
eine Google Auth Platform einrichten (bei „External“ im Status „Testing“ dich selbst als \
Testnutzer eintragen), den Scope drive.readonly freigeben und einen OAuth-Client vom Typ \
„Desktop-App“ herunterladen.";

/// Geparste Desktop-OAuth2-Client-Konfiguration aus `credentials.json`.
#[derive(Clone, PartialEq, Eq)]
pub struct DriveClientCredentials {
    pub client_id: String,
    pub client_secret: String,
    pub auth_uri: String,
    pub token_uri: String,
    pub project_id: Option<String>,
}

impl fmt::Debug for DriveClientCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DriveClientCredentials")
            .field("client_id", &self.client_id)
            .field("client_secret", &"***")
            .field("auth_uri", &self.auth_uri)
            .field("token_uri", &self.token_uri)
            .field("project_id", &self.project_id)
            .finish()
    }
}

/// Im Schlüsselbund abgelegtes Google-Drive-OAuth2-Token (JSON).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDriveToken {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_at: Option<Timestamp>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub token_type: Option<String>,
}

impl fmt::Debug for StoredDriveToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredDriveToken")
            .field("access_token", &"***")
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "***"))
            .field("expires_at", &self.expires_at)
            .field("scope", &self.scope)
            .field("token_type", &self.token_type)
            .finish()
    }
}

impl StoredDriveToken {
    /// `true`, wenn ein nicht-leeres Access-Token noch mindestens 60 Sekunden gültig ist.
    pub fn is_access_token_fresh(&self, now: Timestamp) -> bool {
        if self.access_token.trim().is_empty() {
            return false;
        }
        let cutoff = now + SignedDuration::from_secs(ACCESS_TOKEN_SKEW_SECS);
        self.expires_at.is_none_or(|exp| exp > cutoff)
    }

    /// `true`, wenn ein nicht-leeres Refresh-Token zur Erneuerung vorliegt.
    pub fn is_refreshable(&self) -> bool {
        self.refresh_token
            .as_deref()
            .is_some_and(|val| !val.trim().is_empty())
    }
}

#[derive(Deserialize)]
struct RawCredentialsFile {
    installed: Option<RawInstalledClient>,
    web: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct RawInstalledClient {
    client_id: Option<String>,
    client_secret: Option<String>,
    auth_uri: Option<String>,
    token_uri: Option<String>,
    project_id: Option<String>,
}

fn non_empty_trimmed(opt: Option<String>) -> Option<String> {
    opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn require_field(opt: Option<String>, field: &str) -> Result<String, CoreError> {
    non_empty_trimmed(opt).ok_or_else(|| {
        CoreError::Validation(format!(
            "credentials.json ist unvollständig: Feld „installed.{field}“ fehlt oder ist leer."
        ))
    })
}

fn is_loopback_http(uri: &str) -> bool {
    uri.starts_with("http://127.0.0.1:") || uri.starts_with("http://localhost:")
}

fn validate_oauth_uri(uri: &str, field: &str, allow_http_uris: bool) -> Result<(), CoreError> {
    if uri.starts_with("https://") {
        return Ok(());
    }
    if allow_http_uris && is_loopback_http(uri) {
        return Ok(());
    }
    Err(CoreError::Validation(format!(
        "credentials.json enthält eine unsichere Adresse in „installed.{field}“ (HTTPS erforderlich)."
    )))
}

fn normalize_uri(
    opt: Option<String>,
    fallback: &str,
    field: &str,
    allow_http: bool,
) -> Result<String, CoreError> {
    let uri = non_empty_trimmed(opt).unwrap_or_else(|| fallback.to_string());
    validate_oauth_uri(&uri, field, allow_http)?;
    Ok(uri)
}

/// Parst eine Google-Cloud-`credentials.json` (Typ „Desktop-App“ / `"installed"`).
pub fn parse_credentials_json(
    raw: &str,
    allow_http_uris: bool,
) -> Result<DriveClientCredentials, CoreError> {
    let parsed: RawCredentialsFile = serde_json::from_str(raw).map_err(|_| {
        CoreError::Validation(
            "credentials.json konnte nicht als gültiges JSON gelesen werden.".to_string(),
        )
    })?;

    let installed = match parsed.installed {
        Some(client) => client,
        None if parsed.web.is_some() => {
            return Err(CoreError::Validation(
                "credentials.json gehört zu einer „Webanwendung“ (\"web\"). \
                 Bitte erstelle in der Google Cloud Console einen OAuth-Client vom Typ \
                 „Desktop-App“ (\"installed\")."
                    .to_string(),
            ));
        }
        None => {
            return Err(CoreError::Validation(
                "credentials.json enthält keinen Abschnitt \"installed\". \
                 Bitte einen OAuth-Client vom Typ „Desktop-App“ verwenden."
                    .to_string(),
            ));
        }
    };

    let client_id = require_field(installed.client_id, "client_id")?;
    let client_secret = require_field(installed.client_secret, "client_secret")?;
    let auth_uri = normalize_uri(
        installed.auth_uri,
        DEFAULT_GOOGLE_AUTH_URI,
        "auth_uri",
        allow_http_uris,
    )?;
    let token_uri = normalize_uri(
        installed.token_uri,
        DEFAULT_GOOGLE_TOKEN_URI,
        "token_uri",
        allow_http_uris,
    )?;
    let project_id = non_empty_trimmed(installed.project_id);

    Ok(DriveClientCredentials {
        client_id,
        client_secret,
        auth_uri,
        token_uri,
        project_id,
    })
}

/// Formatiert die klare deutsche Fehlermeldung für eine fehlende `credentials.json`.
pub fn missing_credentials_message(path: &Path) -> String {
    format!(
        "credentials.json fehlt. Lege sie nach {} oder wähle sie in „Import & Einstellungen“ aus. {}",
        path.display(),
        CREDENTIALS_SETUP_HINT
    )
}

/// Liest und validiert `credentials.json` vom Dateisystem.
pub fn load_credentials_file(
    path: &Path,
    allow_http_uris: bool,
) -> Result<DriveClientCredentials, CoreError> {
    let raw = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(CoreError::Validation(missing_credentials_message(path)));
        }
        Err(err) => {
            return Err(CoreError::Validation(format!(
                "credentials.json ({}) konnte nicht gelesen werden: {err}",
                path.display()
            )));
        }
    };
    parse_credentials_json(&raw, allow_http_uris)
}

#[cfg(unix)]
fn restrict_file_permissions(path: &Path) -> Result<(), CoreError> {
    use std::os::unix::fs::PermissionsExt;
    let perms = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(path, perms)?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_file_permissions(_path: &Path) -> Result<(), CoreError> {
    Ok(())
}

/// Validiert `bytes` als `credentials.json`, speichert atomar und setzt unter Unix `0o600`.
pub fn install_credentials_bytes(
    target: &Path,
    bytes: &[u8],
    allow_http_uris: bool,
) -> Result<DriveClientCredentials, CoreError> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        CoreError::Validation("credentials.json muss gültiges UTF-8 enthalten.".to_string())
    })?;
    let creds = parse_credentials_json(text, allow_http_uris)?;
    write_file_atomic(target, bytes)?;
    restrict_file_permissions(target)?;
    Ok(creds)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_INSTALLED: &str = r#"{
        "installed": {
            "client_id": "12345.apps.googleusercontent.com",
            "project_id": "demo-project",
            "auth_uri": "https://accounts.google.com/o/oauth2/auth",
            "token_uri": "https://oauth2.googleapis.com/token",
            "client_secret": "GOCSPX-DummySecret123456",
            "redirect_uris": ["http://localhost"]
        }
    }"#;

    #[test]
    fn parses_valid_installed_credentials_and_redacts_debug_output() {
        let creds = parse_credentials_json(SAMPLE_INSTALLED, false).unwrap();
        assert_eq!(creds.client_id, "12345.apps.googleusercontent.com");
        assert_eq!(creds.project_id.as_deref(), Some("demo-project"));
        assert!(!format!("{creds:?}").contains("GOCSPX-DummySecret123456"));
    }

    #[test]
    fn rejects_web_client_missing_fields_and_insecure_uris() {
        let web = r#"{"web":{"client_id":"a","client_secret":"b"}}"#;
        assert!(
            parse_credentials_json(web, false)
                .unwrap_err()
                .to_string()
                .contains("Desktop-App")
        );

        let missing = r#"{"installed":{"client_id":"a"}}"#;
        assert!(
            parse_credentials_json(missing, false)
                .unwrap_err()
                .to_string()
                .contains("client_secret")
        );

        let no_installed = r#"{"other":{}}"#;
        assert!(
            parse_credentials_json(no_installed, false)
                .unwrap_err()
                .to_string()
                .contains("installed")
        );

        let http_uri = r#"{"installed":{"client_id":"a","client_secret":"b","token_uri":"http://127.0.0.1:8080/tok"}}"#;
        assert!(parse_credentials_json(http_uri, false).is_err());
        assert!(parse_credentials_json(http_uri, true).is_ok());

        let evil_http = r#"{"installed":{"client_id":"a","client_secret":"b","token_uri":"http://evil.example/tok"}}"#;
        assert!(parse_credentials_json(evil_http, true).is_err());
    }

    #[test]
    fn applies_default_google_uris_when_omitted() {
        let minimal = r#"{"installed":{"client_id":"a","client_secret":"b"}}"#;
        let creds = parse_credentials_json(minimal, false).unwrap();
        assert_eq!(creds.auth_uri, DEFAULT_GOOGLE_AUTH_URI);
        assert_eq!(creds.token_uri, DEFAULT_GOOGLE_TOKEN_URI);
    }

    #[test]
    fn token_freshness_and_debug_redaction() {
        let now = jiff::tz::Offset::UTC
            .to_timestamp(jiff::civil::date(2026, 12, 27).at(12, 0, 0, 0))
            .unwrap();
        let token = StoredDriveToken {
            access_token: "ya29.secret_access_1234567890".to_string(),
            refresh_token: Some("1//secret_refresh_1234567890".to_string()),
            expires_at: Some(now + SignedDuration::from_secs(120)),
            scope: Some(DRIVE_READONLY_SCOPE.to_string()),
            token_type: Some("Bearer".to_string()),
        };
        assert!(token.is_access_token_fresh(now));
        assert!(token.is_refreshable());
        assert!(!token.is_access_token_fresh(now + SignedDuration::from_secs(60)));
        let dbg = format!("{token:?}");
        assert!(!dbg.contains("ya29.secret_access"));
        assert!(!dbg.contains("1//secret_refresh"));
    }

    #[test]
    fn install_credentials_validates_before_writing_and_sets_0600() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("credentials.json");
        assert!(install_credentials_bytes(&target, b"{kaputt", false).is_err());
        assert!(!target.exists());

        install_credentials_bytes(&target, SAMPLE_INSTALLED.as_bytes(), false).unwrap();
        assert!(target.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }
}
