//! Google Drive API v3 Client-Funktionen (Liste, Metadaten, Download & PDF-Export).

use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::drive::oauth::{encode_form_body, percent_encode};
use crate::logging::mask_secrets;

/// Basis-URL der Google Drive API v3.
pub const DEFAULT_DRIVE_API_BASE_URL: &str = "https://www.googleapis.com/drive/v3";

/// Anzahl der zuletzt geänderten Einträge pro Drive-Abfrage.
pub const DRIVE_LIST_PAGE_SIZE: u32 = 50;

/// Obere Schutzgrenze für heruntergeladene oder exportierte Drive-Dateien (200 MiB).
pub const MAX_DRIVE_DOWNLOAD_BYTES: u64 = 200 * 1024 * 1024;

pub const MIME_PDF: &str = "application/pdf";
pub const MIME_GOOGLE_DOC: &str = "application/vnd.google-apps.document";
pub const MIME_GOOGLE_SLIDES: &str = "application/vnd.google-apps.presentation";
pub const MIME_GOOGLE_SHEETS: &str = "application/vnd.google-apps.spreadsheet";
pub const MIME_GOOGLE_DRAWING: &str = "application/vnd.google-apps.drawing";
const MIME_GOOGLE_PREFIX: &str = "application/vnd.google-apps.";

/// Grobtyp eines Eintrags im Drive-Picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveItemKind {
    Pdf,
    GoogleDoc,
    GoogleSlides,
    GoogleSheets,
    Other,
}

/// Ein in der Drive-Auswahlliste angezeigter Eintrag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveFileItem {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub kind: DriveItemKind,
    pub modified_time: Option<String>,
    pub size: Option<u64>,
    pub will_export_as_pdf: bool,
}

/// Von Drive zurückgelieferte Roh-Metadaten einer einzelnen Datei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveRemoteMetadata {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    pub modified_time: Option<String>,
    pub size: Option<u64>,
}

/// Interner Fehler der Drive API, trennt HTTP 401 für einmaligen Token-Refresh.
#[derive(Debug)]
pub(crate) enum DriveApiError {
    Unauthorized(String),
    Other(CoreError),
}

impl From<DriveApiError> for CoreError {
    fn from(value: DriveApiError) -> Self {
        match value {
            DriveApiError::Unauthorized(msg) => CoreError::Provider {
                provider: "Google Drive".to_string(),
                message: msg,
            },
            DriveApiError::Other(err) => err,
        }
    }
}

/// `true`, wenn der Google-Workspace-MIME-Typ per `files.export` als PDF abrufbar ist.
pub fn is_exportable_google_mime(mime: &str) -> bool {
    matches!(
        mime,
        MIME_GOOGLE_DOC | MIME_GOOGLE_SLIDES | MIME_GOOGLE_SHEETS | MIME_GOOGLE_DRAWING
    )
}

/// Ordnet einen MIME-Typ dem kompakten Picker-Typ zu.
pub fn classify_drive_mime(mime: &str) -> DriveItemKind {
    match mime {
        MIME_PDF => DriveItemKind::Pdf,
        MIME_GOOGLE_DOC => DriveItemKind::GoogleDoc,
        MIME_GOOGLE_SLIDES => DriveItemKind::GoogleSlides,
        MIME_GOOGLE_SHEETS => DriveItemKind::GoogleSheets,
        _ => DriveItemKind::Other,
    }
}

/// Ergänzt `.pdf`, falls der Name noch nicht auf `.pdf` (case-insensitive) endet.
pub fn ensure_pdf_extension(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.to_ascii_lowercase().ends_with(".pdf") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.pdf")
    }
}

fn drive_url_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"/d/([A-Za-z0-9_-]{10,})|[?&]id=([A-Za-z0-9_-]{10,})").expect("gültige Regex")
    })
}

fn drive_raw_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_-]{10,}$").expect("gültige Regex"))
}

/// Extrahiert und validiert eine Google-Drive-Datei-ID aus URL oder Rohtext.
pub fn parse_drive_id(input: &str) -> Result<String, CoreError> {
    let trimmed = input.trim();
    if let Some(caps) = drive_url_id_regex().captures(trimmed) {
        let matched = caps
            .get(1)
            .or_else(|| caps.get(2))
            .expect("Gruppe 1 oder 2");
        return Ok(matched.as_str().to_string());
    }
    if drive_raw_id_regex().is_match(trimmed) {
        return Ok(trimmed.to_string());
    }
    Err(CoreError::Validation(
        "Ungültiger Google-Drive-Link oder ungültige Datei-ID.".to_string(),
    ))
}

fn escape_drive_query_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

/// Baut den `q`-Filter für PDFs und Google Docs/Slides/Sheets (inkl. optionaler Namenssuche).
pub fn build_list_query(search: Option<&str>) -> String {
    let base = "(mimeType='application/pdf' or \
                mimeType='application/vnd.google-apps.document' or \
                mimeType='application/vnd.google-apps.presentation' or \
                mimeType='application/vnd.google-apps.spreadsheet') and trashed=false";
    let Some(term) = search.map(str::trim).filter(|s| !s.is_empty()) else {
        return base.to_string();
    };
    format!(
        "{base} and name contains '{}'",
        escape_drive_query_value(term)
    )
}

#[derive(Deserialize)]
struct RawDriveErrorEnvelope {
    error: Option<RawDriveErrorBody>,
}

#[derive(Deserialize)]
struct RawDriveErrorBody {
    message: Option<String>,
    status: Option<String>,
    #[serde(default)]
    errors: Vec<RawDriveErrorReason>,
}

#[derive(Deserialize)]
struct RawDriveErrorReason {
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDriveFile {
    id: String,
    name: String,
    mime_type: String,
    modified_time: Option<String>,
    size: Option<String>,
}

#[derive(Deserialize)]
struct RawDriveFileList {
    #[serde(default)]
    files: Vec<RawDriveFile>,
}

fn has_error_reason(body: &RawDriveErrorBody, target: &str) -> bool {
    body.status.as_deref() == Some(target)
        || body
            .errors
            .iter()
            .any(|item| item.reason.as_deref() == Some(target))
}

fn map_forbidden_error(body: Option<&RawDriveErrorBody>, fallback: &str) -> String {
    if let Some(info) = body {
        if has_error_reason(info, "exportSizeLimitExceeded") {
            return "Google Drive lehnt den PDF-Export ab: Datei überschreitet das \
                    10-MB-Exportlimit von Google. Exportiere sie bitte manuell als PDF und wähle \
                    die lokale Datei aus."
                .to_string();
        }
        if has_error_reason(info, "accessNotConfigured")
            || has_error_reason(info, "SERVICE_DISABLED")
        {
            return "Die Google Drive API ist im Cloud-Projekt noch nicht aktiviert. Bitte \
                    aktiviere sie in der Google Cloud Console."
                .to_string();
        }
    }
    format!(
        "HTTP 403: Kein Lesezugriff auf Google Drive ({fallback}). Prüfe Freigabe und den \
         Scope drive.readonly."
    )
}

pub(crate) fn map_drive_http_error(status: u16, raw_body: &str) -> DriveApiError {
    let envelope: Option<RawDriveErrorEnvelope> = serde_json::from_str(raw_body).ok();
    let error_body = envelope.as_ref().and_then(|env| env.error.as_ref());
    let detail = error_body
        .and_then(|b| b.message.as_deref())
        .map(mask_secrets)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| mask_secrets(raw_body.trim()));

    if status == 401 {
        return DriveApiError::Unauthorized(
            "Die Google-Drive-Anmeldung ist abgelaufen (HTTP 401). Bitte melde dich erneut an."
                .to_string(),
        );
    }

    let message = match status {
        403 => map_forbidden_error(error_body, &detail),
        404 => "HTTP 404: Datei in Google Drive nicht gefunden oder für dieses Konto nicht \
                freigegeben."
            .to_string(),
        429 => "HTTP 429: Zu viele Anfragen an Google Drive. Bitte kurz warten und erneut \
                versuchen."
            .to_string(),
        _ => format!("HTTP {status}: Google-Drive-Anfrage fehlgeschlagen ({detail})."),
    };
    DriveApiError::Other(CoreError::Provider {
        provider: "Google Drive".to_string(),
        message,
    })
}

async fn send_drive_get(
    http: &reqwest::Client,
    url: &str,
    access_token: &str,
) -> Result<reqwest::Response, DriveApiError> {
    let response = http
        .get(url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|err| {
            DriveApiError::Other(CoreError::Http(format!(
                "Verbindung zu Google Drive fehlgeschlagen: {}",
                mask_secrets(&err.to_string())
            )))
        })?;
    let status = response.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    Err(map_drive_http_error(status, &body))
}

fn to_file_item(raw: RawDriveFile) -> DriveFileItem {
    let kind = classify_drive_mime(&raw.mime_type);
    let will_export_as_pdf = is_exportable_google_mime(&raw.mime_type);
    let size = raw.size.as_deref().and_then(|s| s.parse::<u64>().ok());
    DriveFileItem {
        id: raw.id,
        name: raw.name,
        mime_type: raw.mime_type,
        kind,
        modified_time: raw.modified_time,
        size,
        will_export_as_pdf,
    }
}

/// Ruft die zuletzt geänderten PDFs und Google Docs/Slides/Sheets ab.
pub(crate) async fn list_files(
    http: &reqwest::Client,
    base_url: &str,
    access_token: &str,
    search: Option<&str>,
) -> Result<Vec<DriveFileItem>, DriveApiError> {
    let q = build_list_query(search);
    let page_size = DRIVE_LIST_PAGE_SIZE.to_string();
    let query = encode_form_body(&[
        ("q", &q),
        ("orderBy", "modifiedTime desc"),
        ("pageSize", &page_size),
        ("fields", "files(id,name,mimeType,modifiedTime,size)"),
        ("supportsAllDrives", "true"),
        ("includeItemsFromAllDrives", "true"),
        ("corpora", "allDrives"),
    ]);
    let url = format!("{}/files?{query}", base_url.trim_end_matches('/'));
    let response = send_drive_get(http, &url, access_token).await?;
    let parsed: RawDriveFileList = response.json().await.map_err(|_| {
        DriveApiError::Other(CoreError::Provider {
            provider: "Google Drive".to_string(),
            message: "Antwort der Drive-Dateiliste konnte nicht gelesen werden.".to_string(),
        })
    })?;
    Ok(parsed.files.into_iter().map(to_file_item).collect())
}

/// Lädt die Metadaten einer einzelnen Datei in Google Drive.
pub(crate) async fn fetch_file_metadata(
    http: &reqwest::Client,
    base_url: &str,
    access_token: &str,
    file_id: &str,
) -> Result<DriveRemoteMetadata, DriveApiError> {
    let url = format!(
        "{}/files/{}?fields=id,name,mimeType,modifiedTime,size&supportsAllDrives=true",
        base_url.trim_end_matches('/'),
        percent_encode(file_id)
    );
    let response = send_drive_get(http, &url, access_token).await?;
    let raw: RawDriveFile = response.json().await.map_err(|_| {
        DriveApiError::Other(CoreError::Provider {
            provider: "Google Drive".to_string(),
            message: "Dateimetadaten von Google Drive konnten nicht gelesen werden.".to_string(),
        })
    })?;
    Ok(DriveRemoteMetadata {
        id: raw.id,
        name: raw.name,
        mime_type: raw.mime_type,
        modified_time: raw.modified_time,
        size: raw.size.as_deref().and_then(|s| s.parse::<u64>().ok()),
    })
}

fn check_size_limit(name: &str, size: u64) -> Result<(), DriveApiError> {
    if size <= MAX_DRIVE_DOWNLOAD_BYTES {
        return Ok(());
    }
    Err(DriveApiError::Other(CoreError::Validation(format!(
        "„{name}“ ist zu groß für den Drive-Import (maximal 200 MiB)."
    ))))
}

/// Exportiert Google-Workspace-Dokumente als PDF oder lädt Binärdateien per `alt=media`.
///
/// Gibt `(Dateiname, Bytes, exported_as_pdf)` zurück.
pub(crate) async fn download_or_export_file(
    http: &reqwest::Client,
    base_url: &str,
    access_token: &str,
    meta: &DriveRemoteMetadata,
) -> Result<(String, Vec<u8>, bool), DriveApiError> {
    let trimmed_base = base_url.trim_end_matches('/');
    let encoded_id = percent_encode(&meta.id);

    let (url, final_name, exported) = if is_exportable_google_mime(&meta.mime_type) {
        (
            format!("{trimmed_base}/files/{encoded_id}/export?mimeType=application%2Fpdf"),
            ensure_pdf_extension(&meta.name),
            true,
        )
    } else if meta.mime_type.starts_with(MIME_GOOGLE_PREFIX) {
        return Err(DriveApiError::Other(CoreError::Validation(format!(
            "„{}“ ist ein nicht exportierbarer Google-Drive-Typ ({}) und kann nicht als Datei angehängt werden.",
            meta.name, meta.mime_type
        ))));
    } else {
        if let Some(size) = meta.size {
            check_size_limit(&meta.name, size)?;
        }
        let name = if meta.mime_type == MIME_PDF {
            ensure_pdf_extension(&meta.name)
        } else {
            meta.name.trim().to_string()
        };
        (
            format!("{trimmed_base}/files/{encoded_id}?alt=media&supportsAllDrives=true"),
            name,
            false,
        )
    };

    let response = send_drive_get(http, &url, access_token).await?;
    let bytes = response.bytes().await.map_err(|err| {
        DriveApiError::Other(CoreError::Http(format!(
            "Download aus Google Drive fehlgeschlagen: {}",
            mask_secrets(&err.to_string())
        )))
    })?;
    check_size_limit(&final_name, bytes.len() as u64)?;
    Ok((final_name, bytes.to_vec(), exported))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_drive_links_and_rejects_invalid_inputs() {
        assert_eq!(
            parse_drive_id("https://drive.google.com/file/d/1AbCdEfGhIjKlMnOp/view?usp=sharing")
                .unwrap(),
            "1AbCdEfGhIjKlMnOp"
        );
        assert_eq!(
            parse_drive_id("https://docs.google.com/document/d/1DocId_123456-xyz/edit").unwrap(),
            "1DocId_123456-xyz"
        );
        assert_eq!(
            parse_drive_id("https://docs.google.com/spreadsheets/d/1SheetId_123456/edit").unwrap(),
            "1SheetId_123456"
        );
        assert_eq!(
            parse_drive_id("https://drive.google.com/open?id=1OpenId_987654").unwrap(),
            "1OpenId_987654"
        );
        assert_eq!(
            parse_drive_id("  1RawFileId_12345  ").unwrap(),
            "1RawFileId_12345"
        );
        assert!(parse_drive_id("short").is_err());
        assert!(parse_drive_id("../etc/passwd").is_err());
        assert!(parse_drive_id("https://drive.google.com/invalid").is_err());
    }

    #[test]
    fn builds_and_escapes_list_query() {
        let base = build_list_query(None);
        assert!(base.contains("application/pdf"));
        assert!(base.contains(MIME_GOOGLE_DOC));
        assert!(base.contains(MIME_GOOGLE_SLIDES));
        assert!(base.contains(MIME_GOOGLE_SHEETS));
        assert!(base.contains("trashed=false"));

        let filtered = build_list_query(Some(r"O'Reilly \ Test"));
        assert!(filtered.contains(r"and name contains 'O\'Reilly \\ Test'"));
    }

    #[test]
    fn ensures_pdf_suffix_and_maps_drive_errors() {
        assert_eq!(ensure_pdf_extension("Notizen"), "Notizen.pdf");
        assert_eq!(ensure_pdf_extension("Bericht.PDF"), "Bericht.PDF");

        let export_limit = map_drive_http_error(
            403,
            r#"{"error":{"errors":[{"reason":"exportSizeLimitExceeded"}]}}"#,
        );
        assert!(CoreError::from(export_limit).to_string().contains("10-MB"));

        let disabled = map_drive_http_error(
            403,
            r#"{"error":{"status":"PERMISSION_DENIED","errors":[{"reason":"accessNotConfigured"}]}}"#,
        );
        assert!(
            CoreError::from(disabled)
                .to_string()
                .contains("noch nicht aktiviert")
        );

        let not_found = map_drive_http_error(404, r#"{"error":{"message":"File not found"}}"#);
        assert!(
            CoreError::from(not_found)
                .to_string()
                .contains("nicht gefunden")
        );

        let rate_limit = map_drive_http_error(429, "{}");
        assert!(
            CoreError::from(rate_limit)
                .to_string()
                .contains("Zu viele Anfragen")
        );
    }
}
