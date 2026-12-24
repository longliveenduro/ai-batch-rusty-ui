//! HTTP-Transport und austauschbares Trait für die Google-Gemini-REST-APIs.
//!
//! Kapselt Files API (Resumable Upload, Get, Download), Batch API
//! (`batchGenerateContent`), Interactions API (Hintergrund-Modus) sowie
//! schnelle `generateContent`-Aufrufe (Auto-Naming). Der API-Key geht
//! ausschließlich im Header `x-goog-api-key` mit und wird niemals geloggt.

use std::fmt;

use async_trait::async_trait;
use jiff::Timestamp;
use reqwest::header::{CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderValue};
use reqwest::{Client, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::CoreError;
use crate::http::{HttpClientConfig, build_http_client, format_reqwest_error};
use crate::logging::mask_secrets;
use crate::provider::Provider;

/// Standard-Basis-URL der Gemini Developer API.
pub const DEFAULT_GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com";

/// Blockgröße für den resumable Upload in die Files API (8 MiB).
pub const UPLOAD_CHUNK_SIZE: usize = 8 * 1024 * 1024;

const MAX_DISPLAY_NAME_CHARS: usize = 100;
const MAX_ERROR_BODY_CHARS: usize = 300;
const API_KEY_HEADER: &str = "x-goog-api-key";

/// Fehler eines Gemini-Transportaufrufs mit optionalem HTTP-Statuscode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeminiApiError {
    pub status_code: Option<u16>,
    pub message: String,
}

impl GeminiApiError {
    pub fn http_status(status_code: u16, message: impl Into<String>) -> Self {
        Self {
            status_code: Some(status_code),
            message: mask_secrets(&message.into()),
        }
    }

    pub fn transport(message: impl Into<String>) -> Self {
        Self {
            status_code: None,
            message: mask_secrets(&message.into()),
        }
    }
}

impl fmt::Display for GeminiApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.status_code {
            Some(code) => write!(f, "HTTP {code}: {}", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for GeminiApiError {}

impl From<GeminiApiError> for CoreError {
    fn from(err: GeminiApiError) -> Self {
        CoreError::Provider {
            provider: Provider::Gemini.display_name().to_string(),
            message: mask_secrets(&err.to_string()),
        }
    }
}

/// Metadaten einer Datei in der Gemini Files API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeminiFileInfo {
    pub name: String,
    pub uri: Option<String>,
    pub mime_type: Option<String>,
    pub state: Option<String>,
    pub expiration_time: Option<Timestamp>,
}

impl GeminiFileInfo {
    /// `true`, wenn die Datei einsatzbereit ist (`ACTIVE` oder ohne expliziten Status).
    pub fn is_active(&self) -> bool {
        match self.state.as_deref() {
            None => true,
            Some(state) => state.eq_ignore_ascii_case("ACTIVE"),
        }
    }

    /// `true`, solange Google die hochgeladene Datei noch verarbeitet.
    pub fn is_processing(&self) -> bool {
        self.state
            .as_deref()
            .is_some_and(|state| state.eq_ignore_ascii_case("PROCESSING"))
    }
}

/// Status-Snapshot eines Gemini-Batch-Jobs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeminiBatchJobInfo {
    pub name: String,
    pub state: String,
    pub model: Option<String>,
    pub responses_file: Option<String>,
    pub error: Option<Value>,
}

/// Austauschbare Schnittstelle für Gemini-API-Aufrufe (produktiv HTTP, in Tests Fake).
#[async_trait]
pub trait GeminiTransport: Send + Sync {
    async fn upload_file(
        &self,
        display_name: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<GeminiFileInfo, GeminiApiError>;

    async fn get_file(&self, name: &str) -> Result<GeminiFileInfo, GeminiApiError>;

    async fn download_file(&self, name: &str) -> Result<Vec<u8>, GeminiApiError>;

    async fn create_batch(
        &self,
        model: &str,
        input_file_name: &str,
        display_name: &str,
    ) -> Result<GeminiBatchJobInfo, GeminiApiError>;

    async fn get_batch(&self, name: &str) -> Result<GeminiBatchJobInfo, GeminiApiError>;

    async fn cancel_batch(&self, name: &str) -> Result<(), GeminiApiError>;

    async fn create_interaction(&self, request: Value) -> Result<Value, GeminiApiError>;

    async fn get_interaction(&self, id: &str) -> Result<Value, GeminiApiError>;

    async fn cancel_interaction(&self, id: &str) -> Result<(), GeminiApiError>;

    async fn generate_content_quick(
        &self,
        model: &str,
        request: Value,
    ) -> Result<Value, GeminiApiError>;
}

/// Normalisiert REST-Batch-Zustände (`BATCH_STATE_*`) auf die SDK-Form (`JOB_STATE_*`).
pub fn normalize_batch_state(raw: &str) -> String {
    let upper = raw.trim().to_ascii_uppercase();
    if let Some(suffix) = upper.strip_prefix("BATCH_STATE_") {
        format!("JOB_STATE_{suffix}")
    } else if upper.is_empty() {
        "JOB_STATE_UNSPECIFIED".to_string()
    } else {
        upper
    }
}

/// Normalisiert eine Datei-Kennung (`files/abc`, volle URI oder `abc`) auf `files/<id>`.
pub fn normalize_file_resource(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(after) = trimmed.rsplit("/files/").next()
        && trimmed.contains("/files/")
    {
        let id = after
            .split([':', '?', '#'])
            .next()
            .unwrap_or(after)
            .trim_end_matches('/');
        return format!("files/{id}");
    }
    if let Some(id) = trimmed.strip_prefix("files/") {
        format!("files/{id}")
    } else {
        format!("files/{trimmed}")
    }
}

/// Normalisiert einen Modellnamen auf `models/<name>`.
pub fn normalize_model_resource(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("models/") {
        trimmed.to_string()
    } else {
        format!("models/{trimmed}")
    }
}

/// Normalisiert eine Batch-Kennung auf `batches/<id>`.
pub fn normalize_batch_resource(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("batches/") {
        trimmed.to_string()
    } else {
        format!("batches/{trimmed}")
    }
}

/// Liefert eine vollständige File-URI für Batch- und Hintergrund-Anfragen.
pub fn file_uri_for(base_url: &str, file_id_or_uri: &str) -> String {
    let trimmed = file_id_or_uri.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    let base = base_url.trim_end_matches('/');
    let resource = normalize_file_resource(trimmed);
    format!("{base}/v1beta/{resource}")
}

fn str_field<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| obj.get(*key).and_then(Value::as_str))
        .filter(|s| !s.is_empty())
}

fn parse_expiration(obj: &Value) -> Option<Timestamp> {
    let raw = str_field(obj, &["expirationTime", "expiration_time"])?;
    raw.parse().ok()
}

fn parse_file_info(value: &Value) -> Result<GeminiFileInfo, GeminiApiError> {
    let obj = value.get("file").unwrap_or(value);
    let name = str_field(obj, &["name"])
        .ok_or_else(|| {
            GeminiApiError::transport("Antwort der Files API enthält keinen Dateinamen.")
        })?
        .to_string();
    Ok(GeminiFileInfo {
        name,
        uri: str_field(obj, &["uri"]).map(ToString::to_string),
        mime_type: str_field(obj, &["mimeType", "mime_type"]).map(ToString::to_string),
        state: str_field(obj, &["state"]).map(ToString::to_string),
        expiration_time: parse_expiration(obj),
    })
}

fn extract_responses_file(value: &Value, metadata: Option<&Value>) -> Option<String> {
    let meta_out = metadata.and_then(|m| m.get("output"));
    let candidates = [
        meta_out.and_then(|o| str_field(o, &["responsesFile", "responses_file"])),
        value
            .get("response")
            .and_then(|r| str_field(r, &["responsesFile", "responses_file"])),
        value
            .get("dest")
            .and_then(|d| str_field(d, &["fileName", "file_name"])),
    ];
    candidates
        .into_iter()
        .flatten()
        .next()
        .map(ToString::to_string)
}

fn parse_batch_job_info(value: &Value) -> Result<GeminiBatchJobInfo, GeminiApiError> {
    let metadata = value.get("metadata");
    let name = str_field(value, &["name"])
        .ok_or_else(|| GeminiApiError::transport("Antwort der Batch API enthält keine Job-ID."))?
        .to_string();
    let raw_state = metadata
        .and_then(|m| str_field(m, &["state"]))
        .or_else(|| str_field(value, &["state"]))
        .unwrap_or("JOB_STATE_UNSPECIFIED");
    let model = metadata
        .and_then(|m| str_field(m, &["model"]))
        .or_else(|| str_field(value, &["model"]))
        .map(ToString::to_string);
    let error = value
        .get("error")
        .or_else(|| metadata.and_then(|m| m.get("error")))
        .filter(|v| !v.is_null())
        .cloned();
    Ok(GeminiBatchJobInfo {
        name,
        state: normalize_batch_state(raw_state),
        model,
        responses_file: extract_responses_file(value, metadata),
        error,
    })
}

fn extract_error_message(body: &str) -> String {
    if let Ok(parsed) = serde_json::from_str::<Value>(body)
        && let Some(msg) = parsed
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
    {
        return mask_secrets(msg);
    }
    let snippet: String = body.trim().chars().take(MAX_ERROR_BODY_CHARS).collect();
    if snippet.is_empty() {
        "Leere Fehlerantwort vom Server.".to_string()
    } else {
        mask_secrets(&snippet)
    }
}

fn map_reqwest_err(err: reqwest::Error) -> GeminiApiError {
    let core_err = format_reqwest_error(Provider::Gemini, &err);
    let message = match core_err {
        CoreError::Provider { message, .. } => message,
        other => other.to_string(),
    };
    GeminiApiError::transport(message)
}

async fn ensure_success(response: Response) -> Result<Response, GeminiApiError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    Err(GeminiApiError::http_status(
        status.as_u16(),
        extract_error_message(&body),
    ))
}

async fn read_json(response: Response) -> Result<Value, GeminiApiError> {
    let ok = ensure_success(response).await?;
    ok.json::<Value>().await.map_err(map_reqwest_err)
}

fn extract_upload_url(headers: &HeaderMap) -> Result<String, GeminiApiError> {
    headers
        .get("x-goog-upload-url")
        .and_then(|v| v.to_str().ok())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .ok_or_else(|| {
            GeminiApiError::transport(
                "Upload-Start lieferte keinen x-goog-upload-url-Header zurück.",
            )
        })
}

fn api_key_header_value(api_key: &str) -> Result<HeaderValue, GeminiApiError> {
    let mut value = HeaderValue::from_str(api_key).map_err(|_| {
        GeminiApiError::transport("Der Gemini API-Key enthält ungültige Header-Zeichen.")
    })?;
    value.set_sensitive(true);
    Ok(value)
}

/// Produktiver `reqwest`-Transport für die Google-Gemini-REST-APIs.
pub struct GeminiHttpTransport {
    base_url: String,
    api_key: String,
    client: Client,
    quick_client: Client,
}

impl GeminiHttpTransport {
    pub fn new(
        api_key: impl Into<String>,
        base_url: impl Into<String>,
        http_config: &HttpClientConfig,
        quick_http_config: &HttpClientConfig,
    ) -> Result<Self, CoreError> {
        let client = build_http_client(http_config)?;
        let quick_client = build_http_client(quick_http_config)?;
        Ok(Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            api_key: api_key.into(),
            client,
            quick_client,
        })
    }

    fn auth_header(&self) -> Result<HeaderValue, GeminiApiError> {
        api_key_header_value(&self.api_key)
    }

    async fn start_resumable_upload(
        &self,
        display_name: &str,
        total_len: usize,
        mime_type: &str,
    ) -> Result<String, GeminiApiError> {
        let url = format!("{}/upload/v1beta/files", self.base_url);
        let safe_display: String = display_name.chars().take(MAX_DISPLAY_NAME_CHARS).collect();
        let body = json!({
            "file": {
                "display_name": safe_display,
                "mime_type": mime_type,
            }
        });
        let response = self
            .client
            .post(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .header(CONTENT_TYPE, "application/json")
            .header("X-Goog-Upload-Protocol", "resumable")
            .header("X-Goog-Upload-Command", "start")
            .header("X-Goog-Upload-Header-Content-Length", total_len.to_string())
            .header("X-Goog-Upload-Header-Content-Type", mime_type)
            .json(&body)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        let ok = ensure_success(response).await?;
        extract_upload_url(ok.headers())
    }

    async fn upload_chunks(
        &self,
        upload_url: &str,
        bytes: &[u8],
    ) -> Result<GeminiFileInfo, GeminiApiError> {
        let mut offset = 0usize;
        let total = bytes.len();
        loop {
            let end = offset.saturating_add(UPLOAD_CHUNK_SIZE).min(total);
            let chunk = &bytes[offset..end];
            let is_final = end >= total;
            let command = if is_final {
                "upload, finalize"
            } else {
                "upload"
            };
            let response = self
                .client
                .post(upload_url)
                .header(API_KEY_HEADER, self.auth_header()?)
                .header(CONTENT_LENGTH, chunk.len().to_string())
                .header("X-Goog-Upload-Offset", offset.to_string())
                .header("X-Goog-Upload-Command", command)
                .body(chunk.to_vec())
                .send()
                .await
                .map_err(map_reqwest_err)?;
            let ok = ensure_success(response).await?;
            if is_final {
                let value = ok.json::<Value>().await.map_err(map_reqwest_err)?;
                return parse_file_info(&value);
            }
            offset = end;
        }
    }
}

#[async_trait]
impl GeminiTransport for GeminiHttpTransport {
    async fn upload_file(
        &self,
        display_name: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<GeminiFileInfo, GeminiApiError> {
        let upload_url = self
            .start_resumable_upload(display_name, bytes.len(), mime_type)
            .await?;
        self.upload_chunks(&upload_url, bytes).await
    }

    async fn get_file(&self, name: &str) -> Result<GeminiFileInfo, GeminiApiError> {
        let resource = normalize_file_resource(name);
        let url = format!("{}/v1beta/{resource}", self.base_url);
        let response = self
            .client
            .get(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        parse_file_info(&read_json(response).await?)
    }

    async fn download_file(&self, name: &str) -> Result<Vec<u8>, GeminiApiError> {
        let resource = normalize_file_resource(name);
        let url = format!(
            "{}/download/v1beta/{resource}:download?alt=media",
            self.base_url
        );
        let response = self
            .client
            .get(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        let ok = ensure_success(response).await?;
        ok.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(map_reqwest_err)
    }

    async fn create_batch(
        &self,
        model: &str,
        input_file_name: &str,
        display_name: &str,
    ) -> Result<GeminiBatchJobInfo, GeminiApiError> {
        let model_res = normalize_model_resource(model);
        let file_res = normalize_file_resource(input_file_name);
        let url = format!("{}/v1beta/{model_res}:batchGenerateContent", self.base_url);
        let body = json!({
            "batch": {
                "displayName": display_name,
                "inputConfig": {
                    "fileName": file_res,
                }
            }
        });
        let response = self
            .client
            .post(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .json(&body)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        parse_batch_job_info(&read_json(response).await?)
    }

    async fn get_batch(&self, name: &str) -> Result<GeminiBatchJobInfo, GeminiApiError> {
        let resource = normalize_batch_resource(name);
        let url = format!("{}/v1beta/{resource}", self.base_url);
        let response = self
            .client
            .get(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        parse_batch_job_info(&read_json(response).await?)
    }

    async fn cancel_batch(&self, name: &str) -> Result<(), GeminiApiError> {
        let resource = normalize_batch_resource(name);
        let url = format!("{}/v1beta/{resource}:cancel", self.base_url);
        let response = self
            .client
            .post(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .json(&json!({}))
            .send()
            .await
            .map_err(map_reqwest_err)?;
        ensure_success(response).await?;
        Ok(())
    }

    async fn create_interaction(&self, request: Value) -> Result<Value, GeminiApiError> {
        let url = format!("{}/v1beta/interactions", self.base_url);
        let response = self
            .client
            .post(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .json(&request)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        read_json(response).await
    }

    async fn get_interaction(&self, id: &str) -> Result<Value, GeminiApiError> {
        let url = format!("{}/v1beta/interactions/{}", self.base_url, id.trim());
        let response = self
            .client
            .get(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        read_json(response).await
    }

    async fn cancel_interaction(&self, id: &str) -> Result<(), GeminiApiError> {
        // Exakter Endpoint aus google-genai 3.3.0 (_gaos/interactions.py): `/cancel` statt `:cancel`.
        let url = format!("{}/v1beta/interactions/{}/cancel", self.base_url, id.trim());
        let response = self
            .client
            .post(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        ensure_success(response).await?;
        Ok(())
    }

    async fn generate_content_quick(
        &self,
        model: &str,
        request: Value,
    ) -> Result<Value, GeminiApiError> {
        let model_res = normalize_model_resource(model);
        let url = format!("{}/v1beta/{model_res}:generateContent", self.base_url);
        let response = self
            .quick_client
            .post(&url)
            .header(API_KEY_HEADER, self.auth_header()?)
            .json(&request)
            .send()
            .await
            .map_err(map_reqwest_err)?;
        read_json(response).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_expiration_and_file_info_serde_preserve_rfc3339_instants() {
        let zulu = parse_expiration(&json!({ "expirationTime": "2026-12-21T10:15:30Z" }));
        assert_eq!(zulu, Some("2026-12-21T10:15:30Z".parse().unwrap()));

        let nanos =
            parse_expiration(&json!({ "expiration_time": "2026-12-21T10:15:30.123456789Z" }));
        assert_eq!(
            nanos,
            Some("2026-12-21T10:15:30.123456789Z".parse().unwrap())
        );

        let offset = parse_expiration(&json!({ "expirationTime": "2026-12-21T12:15:30+02:00" }));
        assert_eq!(offset, zulu);
        assert_eq!(
            parse_expiration(&json!({ "expirationTime": "kein-zeitstempel" })),
            None
        );

        let info = GeminiFileInfo {
            name: "files/abc".to_string(),
            uri: None,
            mime_type: Some("application/pdf".to_string()),
            state: Some("ACTIVE".to_string()),
            expiration_time: zulu,
        };
        let encoded = serde_json::to_value(&info).unwrap();
        assert_eq!(encoded["expiration_time"], "2026-12-21T10:15:30Z");
        assert_eq!(
            serde_json::from_value::<GeminiFileInfo>(encoded).unwrap(),
            info
        );
    }
}
