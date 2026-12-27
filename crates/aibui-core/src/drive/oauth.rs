//! Desktop-OAuth2-Flow (Loopback-Redirect `127.0.0.1:0` + PKCE `S256`) für Google Drive.
//!
//! Verwendet ausschließlich bereits vorhandene Abhängigkeiten (`sha2`, `base64`, `uuid`,
//! `tokio::net`, `reqwest`). Tokens und Autorisierungscodes werden niemals geloggt.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

use crate::CoreError;
use crate::drive::credentials::{DRIVE_READONLY_SCOPE, DriveClientCredentials, StoredDriveToken};
use crate::logging::mask_secrets;

const MAX_CALLBACK_BYTES: usize = 8192;

/// PKCE-Paar nach RFC 7636 (`S256`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
}

impl PkcePair {
    /// Erzeugt einen zufälligen 64-stelligen Verifier (48 Bytes) und dessen SHA-256-Challenge.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 48];
        for chunk in bytes.chunks_mut(16) {
            chunk.copy_from_slice(Uuid::new_v4().as_bytes());
        }
        let verifier = URL_SAFE_NO_PAD.encode(bytes);
        let challenge = s256_challenge(&verifier);
        Self {
            verifier,
            challenge,
        }
    }
}

/// Berechnet die PKCE-Challenge (`BASE64URL(SHA256(verifier))`, ohne Padding).
pub fn s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Erzeugt einen zufälligen CSRF-State-Wert (32 Bytes, Base64URL ohne Padding).
pub fn generate_state() -> String {
    let mut bytes = [0u8; 32];
    for chunk in bytes.chunks_mut(16) {
        chunk.copy_from_slice(Uuid::new_v4().as_bytes());
    }
    URL_SAFE_NO_PAD.encode(bytes)
}

fn is_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~')
}

/// Kodiert einen String gemäß RFC 3986 für URL-Queries und `x-www-form-urlencoded`.
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if is_unreserved(byte) {
            out.push(byte as char);
        } else {
            let _ = write!(&mut out, "%{byte:02X}");
        }
    }
    out
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_percent_byte(bytes: &[u8], idx: usize) -> Option<u8> {
    if bytes[idx] != b'%' || idx + 2 >= bytes.len() {
        return None;
    }
    let hi = hex_nibble(bytes[idx + 1])?;
    let lo = hex_nibble(bytes[idx + 2])?;
    Some((hi << 4) | lo)
}

/// Dekodiert Percent-Encoding (optional mit `+` als Leerzeichen für Form-Daten).
pub fn percent_decode(input: &str, plus_as_space: bool) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0;
    while idx < bytes.len() {
        if plus_as_space && bytes[idx] == b'+' {
            out.push(b' ');
            idx += 1;
        } else if let Some(decoded) = decode_percent_byte(bytes, idx) {
            out.push(decoded);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Serialisiert Schlüssel-Wert-Paare als `application/x-www-form-urlencoded`.
pub fn encode_form_body(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, val)| format!("{}={}", percent_encode(key), percent_encode(val)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Liest Query-Parameter einer URL in eine sortierte Map.
pub fn parse_query_params(query: &str) -> BTreeMap<String, String> {
    let mut params = BTreeMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (raw_key, raw_val) = pair.split_once('=').unwrap_or((pair, ""));
        params.insert(percent_decode(raw_key, true), percent_decode(raw_val, true));
    }
    params
}

/// Erstellt die Google-OAuth2-Autorisierungs-URL mit PKCE (`S256`) und `drive.readonly`.
pub fn build_authorization_url(
    creds: &DriveClientCredentials,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    let query = encode_form_body(&[
        ("client_id", &creds.client_id),
        ("redirect_uri", redirect_uri),
        ("response_type", "code"),
        ("scope", DRIVE_READONLY_SCOPE),
        ("code_challenge", code_challenge),
        ("code_challenge_method", "S256"),
        ("state", state),
        ("access_type", "offline"),
        ("prompt", "consent"),
    ]);
    let sep = if creds.auth_uri.contains('?') {
        '&'
    } else {
        '?'
    };
    format!("{}{sep}{query}", creds.auth_uri)
}

enum CallbackOutcome {
    Code(String),
    Error(CoreError),
    Ignore,
}

fn html_page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"de\"><head><meta charset=\"utf-8\">\
         <title>{title}</title></head><body style=\"font-family:sans-serif;\
         background:#0f1117;color:#e6e9f2;padding:2rem;line-height:1.5;\">\
         <h1>{title}</h1><p>{body}</p></body></html>"
    )
}

async fn write_http_response(stream: &mut TcpStream, status: &str, html: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn parse_request_target(request: &str) -> Option<(&str, &str)> {
    let line = request.lines().next()?;
    let target = line.split_whitespace().nth(1)?;
    Some(target.split_once('?').unwrap_or((target, "")))
}

fn map_callback_error(error: &str, description: Option<&str>) -> CoreError {
    let detail = description
        .map(mask_secrets)
        .filter(|s| !s.trim().is_empty());
    let suffix = detail.map(|d| format!(" ({d})")).unwrap_or_default();
    let message = match error {
        "access_denied" | "org_internal" => format!(
            "Zugriff blockiert ({error}){suffix}. Prüfe in der Google Auth Platform, ob dein \
             Google-Konto im Status „Testing“ als Testnutzer eingetragen ist und die Freigabe \
             bestätigt wurde."
        ),
        _ => format!("Die Google-Anmeldung wurde abgelehnt ({error}){suffix}."),
    };
    CoreError::Provider {
        provider: "Google Drive".to_string(),
        message,
    }
}

fn evaluate_callback_params(query: &str, expected_state: &str) -> CallbackOutcome {
    let params = parse_query_params(query);
    if let Some(error) = params.get("error") {
        let desc = params.get("error_description").map(String::as_str);
        return CallbackOutcome::Error(map_callback_error(error, desc));
    }
    let Some(state) = params.get("state") else {
        return CallbackOutcome::Error(CoreError::Provider {
            provider: "Google Drive".to_string(),
            message: "Rückmeldung vom Browser enthielt keinen Sicherheits-State.".to_string(),
        });
    };
    if state != expected_state {
        return CallbackOutcome::Error(CoreError::Provider {
            provider: "Google Drive".to_string(),
            message:
                "Sicherheitsprüfung (OAuth-State) fehlgeschlagen. Bitte Anmeldung erneut starten."
                    .to_string(),
        });
    }
    match params.get("code").filter(|c| !c.trim().is_empty()) {
        Some(code) => CallbackOutcome::Code(code.clone()),
        None => CallbackOutcome::Error(CoreError::Provider {
            provider: "Google Drive".to_string(),
            message: "Rückmeldung vom Browser enthielt keinen Autorisierungscode.".to_string(),
        }),
    }
}

async fn handle_callback_connection(
    mut stream: TcpStream,
    expected_state: &str,
) -> CallbackOutcome {
    let mut buf = vec![0u8; MAX_CALLBACK_BYTES];
    let read = stream.read(&mut buf).await.unwrap_or(0);
    let request = String::from_utf8_lossy(&buf[..read]);
    let Some((path, query)) = parse_request_target(&request) else {
        write_http_response(&mut stream, "400 Bad Request", "").await;
        return CallbackOutcome::Ignore;
    };
    if !matches!(path, "/" | "/callback") {
        write_http_response(&mut stream, "404 Not Found", "").await;
        return CallbackOutcome::Ignore;
    }

    let outcome = evaluate_callback_params(query, expected_state);
    match &outcome {
        CallbackOutcome::Code(_) => {
            let page = html_page(
                "Anmeldung erfolgreich",
                "Anmeldung bei Google Drive erfolgreich – du kannst dieses Fenster schließen \
                 und zu AI Batch Rusty UI zurückkehren.",
            );
            write_http_response(&mut stream, "200 OK", &page).await;
        }
        CallbackOutcome::Error(_) => {
            let page = html_page(
                "Anmeldung fehlgeschlagen",
                "Die Anmeldung bei Google Drive konnte nicht abgeschlossen werden. Details \
                 stehen in AI Batch Rusty UI.",
            );
            write_http_response(&mut stream, "400 Bad Request", &page).await;
        }
        CallbackOutcome::Ignore => {}
    }
    outcome
}

/// Wartet auf den OAuth2-Loopback-Redirect auf `listener` bis `timeout`.
pub async fn await_loopback_callback(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<String, CoreError> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let accepted = tokio::time::timeout_at(deadline, listener.accept()).await;
        let Ok(result) = accepted else {
            return Err(CoreError::Provider {
                provider: "Google Drive".to_string(),
                message: "Die Anmeldung bei Google Drive wurde nicht rechtzeitig im Browser \
                          abgeschlossen."
                    .to_string(),
            });
        };
        let (stream, _) = result.map_err(|err| {
            CoreError::Http(format!("Lokaler OAuth-Callback fehlgeschlagen: {err}"))
        })?;
        match handle_callback_connection(stream, expected_state).await {
            CallbackOutcome::Code(code) => return Ok(code),
            CallbackOutcome::Error(err) => return Err(err),
            CallbackOutcome::Ignore => continue,
        }
    }
}

/// Interner Fehler beim OAuth-Token-Abruf, unterscheidet `invalid_grant` von Netz-/Serverfehlern.
#[derive(Debug)]
pub(crate) enum OAuthTokenError {
    InvalidGrant(String),
    Other(CoreError),
}

impl From<OAuthTokenError> for CoreError {
    fn from(value: OAuthTokenError) -> Self {
        match value {
            OAuthTokenError::InvalidGrant(msg) => CoreError::Provider {
                provider: "Google Drive".to_string(),
                message: msg,
            },
            OAuthTokenError::Other(err) => err,
        }
    }
}

#[derive(Deserialize)]
struct RawOAuthError {
    error: Option<String>,
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct RawTokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
    scope: Option<String>,
    token_type: Option<String>,
}

pub(crate) fn map_oauth_http_error(status: u16, body: &str) -> OAuthTokenError {
    let parsed: Option<RawOAuthError> = serde_json::from_str(body).ok();
    let code = parsed
        .as_ref()
        .and_then(|e| e.error.as_deref())
        .unwrap_or("");
    let detail = parsed
        .as_ref()
        .and_then(|e| e.error_description.as_deref())
        .map(mask_secrets);

    if code == "invalid_grant" {
        return OAuthTokenError::InvalidGrant(
            "Die Google-Drive-Anmeldung ist abgelaufen oder wurde widerrufen (im \
             Google-Auth-Status „Testing“ laufen Tokens nach 7 Tagen ab). Bitte melde dich \
             im Browser neu an."
                .to_string(),
        );
    }

    let message = match code {
        "invalid_client" | "unauthorized_client" => {
            "Die credentials.json wurde von Google abgelehnt (invalid_client). Prüfe, ob ein \
             OAuth-Client vom Typ „Desktop-App“ verwendet wird."
                .to_string()
        }
        "access_denied" => {
            "Zugriff von Google verweigert (access_denied). Prüfe, ob dein Konto in der \
             Google Auth Platform als Testnutzer eingetragen ist."
                .to_string()
        }
        _ => {
            let extra = detail
                .filter(|s| !s.trim().is_empty())
                .or_else(|| (!code.is_empty()).then(|| code.to_string()))
                .unwrap_or_else(|| mask_secrets(body.trim()));
            format!("HTTP {status}: Token-Anfrage bei Google fehlgeschlagen ({extra}).")
        }
    };
    OAuthTokenError::Other(CoreError::Provider {
        provider: "Google Drive".to_string(),
        message,
    })
}

fn parse_token_response(
    body: &str,
    now: Timestamp,
    previous_refresh: Option<&str>,
) -> Result<StoredDriveToken, OAuthTokenError> {
    let raw: RawTokenResponse = serde_json::from_str(body).map_err(|_| {
        OAuthTokenError::Other(CoreError::Provider {
            provider: "Google Drive".to_string(),
            message: "Ungültige Token-Antwort von Google erhalten.".to_string(),
        })
    })?;
    let access_token = raw
        .access_token
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| {
            OAuthTokenError::Other(CoreError::Provider {
                provider: "Google Drive".to_string(),
                message: "Token-Antwort von Google enthielt kein access_token.".to_string(),
            })
        })?;
    let refresh_token = raw
        .refresh_token
        .filter(|t| !t.trim().is_empty())
        .or_else(|| previous_refresh.map(ToOwned::to_owned));
    let expires_at = raw
        .expires_in
        .filter(|secs| *secs > 0)
        .map(|secs| now + SignedDuration::from_secs(secs));
    Ok(StoredDriveToken {
        access_token,
        refresh_token,
        expires_at,
        scope: raw.scope,
        token_type: raw.token_type,
    })
}

async fn post_token_form(
    http: &reqwest::Client,
    token_uri: &str,
    pairs: &[(&str, &str)],
    now: Timestamp,
    previous_refresh: Option<&str>,
) -> Result<StoredDriveToken, OAuthTokenError> {
    let response = http
        .post(token_uri)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(encode_form_body(pairs))
        .send()
        .await
        .map_err(|err| {
            OAuthTokenError::Other(CoreError::Http(format!(
                "Verbindung zu Google OAuth fehlgeschlagen: {}",
                mask_secrets(&err.to_string())
            )))
        })?;
    let status = response.status().as_u16();
    let body = response.text().await.map_err(|err| {
        OAuthTokenError::Other(CoreError::Http(format!(
            "Antwort von Google OAuth nicht lesbar: {}",
            mask_secrets(&err.to_string())
        )))
    })?;
    if !(200..300).contains(&status) {
        return Err(map_oauth_http_error(status, &body));
    }
    parse_token_response(&body, now, previous_refresh)
}

/// Tauscht einen Autorisierungscode inkl. PKCE-`code_verifier` gegen OAuth-Tokens.
pub async fn exchange_authorization_code(
    http: &reqwest::Client,
    creds: &DriveClientCredentials,
    code: &str,
    code_verifier: &str,
    redirect_uri: &str,
    now: Timestamp,
) -> Result<StoredDriveToken, CoreError> {
    let pairs = [
        ("client_id", creds.client_id.as_str()),
        ("client_secret", creds.client_secret.as_str()),
        ("code", code),
        ("code_verifier", code_verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", redirect_uri),
    ];
    post_token_form(http, &creds.token_uri, &pairs, now, None)
        .await
        .map_err(Into::into)
}

/// Erneuert ein abgelaufenes Access-Token per Refresh-Token.
pub(crate) async fn refresh_access_token(
    http: &reqwest::Client,
    creds: &DriveClientCredentials,
    refresh_token: &str,
    now: Timestamp,
) -> Result<StoredDriveToken, OAuthTokenError> {
    let pairs = [
        ("client_id", creds.client_id.as_str()),
        ("client_secret", creds.client_secret.as_str()),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
    ];
    post_token_form(http, &creds.token_uri, &pairs, now, Some(refresh_token)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_matches_rfc_7636_test_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            s256_challenge(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let pair = PkcePair::generate();
        assert_eq!(pair.verifier.len(), 64);
        assert_eq!(pair.challenge, s256_challenge(&pair.verifier));
        assert_eq!(generate_state().len(), 43);
    }

    #[test]
    fn query_and_form_roundtrip_handles_unicode_and_spaces() {
        let encoded = encode_form_body(&[("q", "a+b & c/d"), ("name", "Bericht ü")]);
        let parsed = parse_query_params(&encoded);
        assert_eq!(parsed.get("q").map(String::as_str), Some("a+b & c/d"));
        assert_eq!(parsed.get("name").map(String::as_str), Some("Bericht ü"));
    }

    #[test]
    fn authorization_url_contains_pkce_scope_and_offline_params() {
        let creds = DriveClientCredentials {
            client_id: "cid.apps.googleusercontent.com".to_string(),
            client_secret: "GOCSPX-secret".to_string(),
            auth_uri: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
            token_uri: "https://oauth2.googleapis.com/token".to_string(),
            project_id: None,
        };
        let url = build_authorization_url(&creds, "http://127.0.0.1:4321/", "st-1", "ch-1");
        assert!(url.contains("client_id=cid.apps.googleusercontent.com"));
        assert!(url.contains("code_challenge=ch-1"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("state=st-1"));
        assert!(url.contains("access_type=offline"));
        assert!(url.contains("prompt=consent"));
        assert!(url.contains("drive.readonly"));
        assert!(!url.contains("GOCSPX-secret"));
    }

    #[test]
    fn maps_invalid_grant_invalid_client_and_access_denied_in_german() {
        let grant = map_oauth_http_error(400, r#"{"error":"invalid_grant"}"#);
        assert!(
            matches!(grant, OAuthTokenError::InvalidGrant(ref msg) if msg.contains("7 Tagen") && msg.contains("Testing"))
        );

        let client = map_oauth_http_error(401, r#"{"error":"invalid_client"}"#);
        assert!(CoreError::from(client).to_string().contains("Desktop-App"));

        let denied = map_callback_error("access_denied", Some("not a test user"));
        assert!(denied.to_string().contains("Zugriff blockiert"));
        assert!(denied.to_string().contains("Testnutzer"));
    }
}
