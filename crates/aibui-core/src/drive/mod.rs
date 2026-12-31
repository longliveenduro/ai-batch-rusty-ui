//! Optionale Google-Drive-Integration (Desktop-OAuth2 Loopback + PKCE, Token im Schlüsselbund).
//!
//! Heruntergeladene PDFs, als PDF exportierte Google-Workspace-Dokumente und per Link
//! importierte Dateien werden atomar unter `<data_dir>/drive-imports/<safe_id>/<safe_name>`
//! gespeichert und durchlaufen anschließend exakt dieselbe Anbieter-Endungsprüfung und
//! SHA-256-Cache-Pipeline wie lokale Dateien.

pub mod api;
pub mod credentials;
pub mod discovery;
pub mod oauth;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use crate::CoreError;
use crate::artifacts::{safe_part, write_file_atomic};
use crate::drive::api::{
    DEFAULT_DRIVE_API_BASE_URL, DriveApiError, DriveFileItem, download_or_export_file,
    fetch_file_metadata, list_files, parse_drive_id,
};
use crate::drive::credentials::{
    DriveClientCredentials, DriveCredentialsSource, StoredDriveToken, embedded_app_credentials,
    install_credentials_bytes, install_credentials_json_text, install_credentials_pair,
    load_credentials_file, missing_credentials_message, remove_credentials_file,
};
use crate::drive::discovery::{
    DiscoveryRoot, DriveCredentialCandidate, default_discovery_roots,
    discover_credential_candidates,
};
use crate::drive::oauth::{
    OAuthTokenError, PkcePair, await_loopback_callback, build_authorization_url,
    exchange_authorization_code, generate_state, refresh_access_token,
};
use crate::http::{HttpClientConfig, build_http_client};
use crate::logging::{mask_secrets, size_text};
use crate::secrets::{DRIVE_OAUTH_KEYRING_ACCOUNT, SecretStore};
use crate::storage::AppPaths;

/// Standard-Wartezeit für den OAuth2-Abschluss im Systembrowser (3 Minuten).
pub const DEFAULT_OAUTH_TIMEOUT: Duration = Duration::from_secs(180);

/// Aktueller Konfigurations- und Verbindungsstatus von Google Drive (ohne Geheimnisse).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveStatus {
    pub credentials_configured: bool,
    pub credentials_source: DriveCredentialsSource,
    pub embedded_credentials_available: bool,
    pub custom_credentials_present: bool,
    pub credentials_path: String,
    pub credentials_error: Option<String>,
    pub connected: bool,
    pub token_expired: bool,
}

/// Freigegebene Google-Cloud-Console-Seiten für den In-App-Einrichtungsassistenten (Allowlist).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveSetupPage {
    EnableDriveApi,
    AuthPlatformOverview,
    AuthPlatformAudience,
    AuthPlatformClients,
}

impl DriveSetupPage {
    /// Liefert die zugehörige feste HTTPS-URL der Google Cloud Console.
    pub fn url(self) -> &'static str {
        match self {
            Self::EnableDriveApi => {
                "https://console.cloud.google.com/apis/library/drive.googleapis.com"
            }
            Self::AuthPlatformOverview => "https://console.cloud.google.com/auth/overview",
            Self::AuthPlatformAudience => "https://console.cloud.google.com/auth/audience",
            Self::AuthPlatformClients => "https://console.cloud.google.com/auth/clients",
        }
    }
}

/// Ergebnis einer einzelnen importierten Google-Drive-Datei.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveImportResult {
    pub file_id: String,
    pub name: String,
    pub local_path: String,
    pub mime_type: String,
    pub exported_as_pdf: bool,
    pub size: u64,
}

/// Ergebnis eines Batch-Imports aus dem Drive-Picker (inkl. dateibezogener Teilfehler).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveImportBatchResult {
    pub imported: Vec<DriveImportResult>,
    pub errors: Vec<String>,
}

/// Öffnet eine URL im Systembrowser (austauschbar in Offline-Tests).
pub trait BrowserOpener: Send + Sync {
    fn open_url(&self, url: &str) -> Result<(), CoreError>;
}

/// Produktiver Browser-Starter über `xdg-open` (Linux), `open` (macOS) bzw. `cmd /C start` (Windows).
#[derive(Debug, Default)]
pub struct XdgBrowserOpener;

impl BrowserOpener for XdgBrowserOpener {
    fn open_url(&self, url: &str) -> Result<(), CoreError> {
        if !url.starts_with("https://") {
            return Err(CoreError::Validation(
                "Aus Sicherheitsgründen dürfen nur HTTPS-Anmelde-URLs im Browser geöffnet werden."
                    .to_string(),
            ));
        }
        #[cfg(target_os = "linux")]
        let mut command = {
            let mut cmd = Command::new("xdg-open");
            cmd.arg(url);
            cmd
        };
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut cmd = Command::new("open");
            cmd.arg(url);
            cmd
        };
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "start", ""]).arg(url);
            cmd
        };

        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| {
                CoreError::Io(std::io::Error::new(
                    err.kind(),
                    format!("Browser konnte nicht geöffnet werden: {err}"),
                ))
            })?;
        Ok(())
    }
}

/// Laufzeitkonfiguration für [`DriveService`].
#[derive(Debug, Clone)]
pub struct DriveConfig {
    pub credentials_file: PathBuf,
    pub imports_dir: PathBuf,
    pub api_base_url: String,
    pub oauth_timeout: Duration,
    pub allow_http_uris: bool,
    pub http_config: HttpClientConfig,
    pub embedded_credentials: Option<DriveClientCredentials>,
    pub discovery_roots: Option<Vec<DiscoveryRoot>>,
}

impl DriveConfig {
    /// Produktive Konfiguration aus [`AppPaths`] (inkl. IPv4-first für `.googleapis.com`).
    pub fn from_paths(paths: &AppPaths) -> Self {
        Self {
            credentials_file: paths.credentials_file.clone(),
            imports_dir: paths.drive_imports_dir.clone(),
            api_base_url: DEFAULT_DRIVE_API_BASE_URL.to_string(),
            oauth_timeout: DEFAULT_OAUTH_TIMEOUT,
            allow_http_uris: false,
            http_config: HttpClientConfig::default(),
            embedded_credentials: embedded_app_credentials(),
            discovery_roots: None,
        }
    }

    /// Test-Konfiguration für lokale HTTP-Mock-Server (ohne IPv4-first und ohne Home-Scan).
    pub fn for_test(
        credentials_file: PathBuf,
        imports_dir: PathBuf,
        api_base_url: String,
        oauth_timeout: Duration,
    ) -> Self {
        Self {
            credentials_file,
            imports_dir,
            api_base_url,
            oauth_timeout,
            allow_http_uris: true,
            http_config: HttpClientConfig::quick().without_ipv4_first(),
            embedded_credentials: None,
            discovery_roots: Some(Vec::new()),
        }
    }

    /// Setzt optionale eingebettete App-Credentials (z. B. in Offline-Tests).
    pub fn with_embedded_credentials(mut self, creds: DriveClientCredentials) -> Self {
        self.embedded_credentials = Some(creds);
        self
    }

    /// Überschreibt die Suchordner für [`DriveService::discover_credentials`].
    pub fn with_discovery_roots(mut self, roots: Vec<DiscoveryRoot>) -> Self {
        self.discovery_roots = Some(roots);
        self
    }
}

struct CredentialsResolution {
    credentials: Option<DriveClientCredentials>,
    source: DriveCredentialsSource,
    custom_present: bool,
    error: Option<String>,
}

fn not_connected_error() -> CoreError {
    CoreError::Provider {
        provider: "Google Drive".to_string(),
        message: "Nicht mit Google Drive verbunden. Klicke auf „Mit Google Drive verbinden“, \
                  um die Anmeldung im Browser zu starten."
            .to_string(),
    }
}

fn expired_unrefreshable_message() -> String {
    "Die Google-Drive-Anmeldung ist abgelaufen und lässt sich nicht automatisch erneuern \
     (im Status „Testing“ laufen Tokens nach 7 Tagen ab). Bitte melde dich im Browser neu an."
        .to_string()
}

fn load_stored_token(secrets: &dyn SecretStore) -> Option<StoredDriveToken> {
    let raw = secrets
        .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
        .ok()
        .flatten()?;
    match serde_json::from_str::<StoredDriveToken>(&raw) {
        Ok(token) => Some(token),
        Err(_) => {
            tracing::warn!("Gespeichertes Google-Drive-Token ist beschädigt und wird verworfen");
            let _ = secrets.delete_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT);
            None
        }
    }
}

fn save_stored_token(secrets: &dyn SecretStore, token: &StoredDriveToken) -> Result<(), CoreError> {
    let json = serde_json::to_string(token).map_err(|_| {
        CoreError::Secret("Google-Drive-Token konnte nicht serialisiert werden.".to_string())
    })?;
    secrets.set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, &json)
}

fn cleanup_stale_files_in_folder(folder: &Path, keep_name: &str) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|s| s.to_str());
        if path.is_file() && name != Some(keep_name) {
            let _ = fs::remove_file(&path);
        }
    }
}

fn save_imported_file(
    imports_dir: &Path,
    file_id: &str,
    filename: &str,
    bytes: &[u8],
) -> Result<(String, PathBuf), CoreError> {
    let safe_id = safe_part(file_id, "drive");
    let safe_name = safe_part(filename, "datei.pdf");
    let folder = imports_dir.join(safe_id);
    fs::create_dir_all(&folder)?;
    cleanup_stale_files_in_folder(&folder, &safe_name);
    let target = folder.join(&safe_name);
    write_file_atomic(&target, bytes)?;
    Ok((safe_name, target))
}

fn collect_unique_drive_ids(refs: &[String]) -> (Vec<String>, Vec<String>) {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    let mut errors = Vec::new();
    for raw in refs {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match parse_drive_id(trimmed) {
            Ok(id) if seen.insert(id.clone()) => ids.push(id),
            Ok(_) => {}
            Err(err) => errors.push(err.to_string()),
        }
    }
    (ids, errors)
}

/// Service für Google-Drive-OAuth2-Anmeldung, Dateisuche und lokalen Import.
pub struct DriveService<S: SecretStore + 'static, B: BrowserOpener + 'static> {
    config: DriveConfig,
    secrets: Arc<S>,
    browser: Arc<B>,
    http: reqwest::Client,
}

impl<S: SecretStore + 'static, B: BrowserOpener + 'static> DriveService<S, B> {
    /// Erstellt einen neuen [`DriveService`] mit konfiguriertem `reqwest`-Client.
    pub fn new(config: DriveConfig, secrets: Arc<S>, browser: Arc<B>) -> Result<Self, CoreError> {
        let http = build_http_client(&config.http_config)?;
        Ok(Self {
            config,
            secrets,
            browser,
            http,
        })
    }

    fn blocking_secret<T, F>(
        &self,
        op: F,
    ) -> impl std::future::Future<Output = Result<T, CoreError>>
    where
        T: Send + 'static,
        F: FnOnce(&S) -> Result<T, CoreError> + Send + 'static,
    {
        let secrets = Arc::clone(&self.secrets);
        async move {
            tokio::task::spawn_blocking(move || op(secrets.as_ref()))
                .await
                .map_err(|err| {
                    CoreError::Secret(format!("Schlüsselbund-Aufgabe abgebrochen: {err}"))
                })?
        }
    }

    fn resolve_credentials(&self) -> CredentialsResolution {
        if self.config.credentials_file.exists() {
            return match load_credentials_file(
                &self.config.credentials_file,
                self.config.allow_http_uris,
            ) {
                Ok(creds) => CredentialsResolution {
                    credentials: Some(creds),
                    source: DriveCredentialsSource::File,
                    custom_present: true,
                    error: None,
                },
                Err(err) => CredentialsResolution {
                    credentials: None,
                    source: DriveCredentialsSource::None,
                    custom_present: true,
                    error: Some(mask_secrets(&err.to_string())),
                },
            };
        }
        if let Some(embedded) = self.config.embedded_credentials.clone() {
            return CredentialsResolution {
                credentials: Some(embedded),
                source: DriveCredentialsSource::Embedded,
                custom_present: false,
                error: None,
            };
        }
        CredentialsResolution {
            credentials: None,
            source: DriveCredentialsSource::None,
            custom_present: false,
            error: None,
        }
    }

    fn build_status(
        &self,
        resolved: CredentialsResolution,
        token: Option<StoredDriveToken>,
    ) -> DriveStatus {
        let now = Timestamp::now();
        let connected = token.is_some();
        let token_expired = token
            .as_ref()
            .is_some_and(|tok| !tok.is_access_token_fresh(now) && !tok.is_refreshable());
        DriveStatus {
            credentials_configured: resolved.credentials.is_some(),
            credentials_source: resolved.source,
            embedded_credentials_available: self.config.embedded_credentials.is_some(),
            custom_credentials_present: resolved.custom_present,
            credentials_path: self.config.credentials_file.display().to_string(),
            credentials_error: resolved.error,
            connected,
            token_expired,
        }
    }

    /// Ermittelt den aktuellen Status synchron (ohne Netzwerkzugriff).
    pub fn status_sync(&self) -> DriveStatus {
        let resolved = self.resolve_credentials();
        let token = load_stored_token(self.secrets.as_ref());
        self.build_status(resolved, token)
    }

    /// Ermittelt den aktuellen Status asynchron (Keyring in `spawn_blocking`).
    pub async fn status(&self) -> DriveStatus {
        let resolved = self.resolve_credentials();
        let token = self
            .blocking_secret(|store| Ok(load_stored_token(store)))
            .await
            .ok()
            .flatten();
        self.build_status(resolved, token)
    }

    fn active_client_id(&self) -> Option<String> {
        self.resolve_credentials()
            .credentials
            .map(|creds| creds.client_id)
    }

    fn invalidate_token_if_client_changed(
        &self,
        previous_client_id: Option<&str>,
        next_client_id: Option<&str>,
    ) {
        if previous_client_id != next_client_id {
            let _ = self
                .secrets
                .delete_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT);
            tracing::info!(
                "Google-Drive-Token nach Wechsel der OAuth-Client-ID aus dem Schlüsselbund entfernt"
            );
        }
    }

    fn finalize_credentials_change(&self, previous_client_id: Option<&str>) -> DriveStatus {
        let next_client_id = self.active_client_id();
        self.invalidate_token_if_client_changed(previous_client_id, next_client_id.as_deref());
        self.status_sync()
    }

    /// Validiert eine gewählte JSON-Datei und installiert sie als `credentials.json` (`0o600`).
    pub fn install_credentials_file(&self, source_path: &Path) -> Result<DriveStatus, CoreError> {
        let previous = self.active_client_id();
        let bytes = fs::read(source_path).map_err(|err| {
            CoreError::Validation(format!(
                "Die gewählte credentials.json konnte nicht gelesen werden: {err}"
            ))
        })?;
        install_credentials_bytes(
            &self.config.credentials_file,
            &bytes,
            self.config.allow_http_uris,
        )?;
        Ok(self.finalize_credentials_change(previous.as_deref()))
    }

    /// Validiert eingefügten JSON-Text und installiert ihn als `credentials.json` (`0o600`).
    pub fn install_credentials_json(&self, raw_json: &str) -> Result<DriveStatus, CoreError> {
        let previous = self.active_client_id();
        install_credentials_json_text(
            &self.config.credentials_file,
            raw_json,
            self.config.allow_http_uris,
        )?;
        Ok(self.finalize_credentials_change(previous.as_deref()))
    }

    /// Erzeugt `credentials.json` (`0o600`) aus Client-ID & Client-Secret.
    pub fn install_credentials_pair(
        &self,
        client_id: &str,
        client_secret: &str,
        project_id: Option<&str>,
    ) -> Result<DriveStatus, CoreError> {
        let previous = self.active_client_id();
        install_credentials_pair(
            &self.config.credentials_file,
            client_id,
            client_secret,
            project_id,
            self.config.allow_http_uris,
        )?;
        Ok(self.finalize_credentials_change(previous.as_deref()))
    }

    /// Entfernt eine lokale `credentials.json` (fällt ggf. sauber auf den integrierten Client zurück).
    pub fn remove_credentials(&self) -> Result<DriveStatus, CoreError> {
        let previous = self.active_client_id();
        remove_credentials_file(&self.config.credentials_file)?;
        Ok(self.finalize_credentials_change(previous.as_deref()))
    }

    /// Durchsucht bekannte lokale Ordner nach gültigen Desktop-OAuth2-JSON-Dateien.
    pub fn discover_credentials(&self) -> Vec<DriveCredentialCandidate> {
        let roots = self
            .config
            .discovery_roots
            .clone()
            .unwrap_or_else(default_discovery_roots);
        discover_credential_candidates(
            &roots,
            Some(&self.config.credentials_file),
            self.config.allow_http_uris,
        )
    }

    /// Öffnet eine freigegebene Google-Cloud-Console-Einrichtungsseite im Systembrowser.
    pub fn open_setup_page(&self, page: DriveSetupPage) -> Result<(), CoreError> {
        self.browser.open_url(page.url())
    }

    fn load_credentials(&self) -> Result<DriveClientCredentials, CoreError> {
        if self.config.credentials_file.exists() {
            return load_credentials_file(
                &self.config.credentials_file,
                self.config.allow_http_uris,
            );
        }
        if let Some(embedded) = self.config.embedded_credentials.clone() {
            return Ok(embedded);
        }
        Err(CoreError::Validation(missing_credentials_message(
            &self.config.credentials_file,
        )))
    }

    /// Führt den expliziten Desktop-OAuth2-Flow (Loopback + PKCE) durch und speichert das Token im Schlüsselbund.
    pub async fn connect(&self) -> Result<DriveStatus, CoreError> {
        let creds = self.load_credentials()?;
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|err| {
            CoreError::Http(format!(
                "Lokaler OAuth-Redirect-Port konnte nicht geöffnet werden: {err}"
            ))
        })?;
        let port = listener.local_addr()?.port();
        let redirect_uri = format!("http://127.0.0.1:{port}/");
        let pkce = PkcePair::generate();
        let state = generate_state();
        let auth_url = build_authorization_url(&creds, &redirect_uri, &state, &pkce.challenge);

        let browser = Arc::clone(&self.browser);
        tokio::task::spawn_blocking(move || browser.open_url(&auth_url))
            .await
            .map_err(|err| CoreError::Http(format!("Browser-Aufruf abgebrochen: {err}")))??;

        let code = await_loopback_callback(listener, &state, self.config.oauth_timeout).await?;
        let token = exchange_authorization_code(
            &self.http,
            &creds,
            &code,
            &pkce.verifier,
            &redirect_uri,
            Timestamp::now(),
        )
        .await?;
        self.blocking_secret(move |store| save_stored_token(store, &token))
            .await?;
        tracing::info!("Google-Drive-Anmeldung erfolgreich im Schlüsselbund gespeichert");
        Ok(self.status().await)
    }

    /// Entfernt das gespeicherte OAuth2-Token aus dem Schlüsselbund.
    pub async fn disconnect(&self) -> Result<DriveStatus, CoreError> {
        self.blocking_secret(|store| store.delete_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT))
            .await?;
        tracing::info!("Google-Drive-Token aus dem Schlüsselbund entfernt");
        Ok(self.status().await)
    }

    async fn clear_token(&self) {
        let _ = self
            .blocking_secret(|store| store.delete_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT))
            .await;
    }

    async fn perform_token_refresh(
        &self,
        creds: &DriveClientCredentials,
        refresh_token: &str,
    ) -> Result<String, CoreError> {
        match refresh_access_token(&self.http, creds, refresh_token, Timestamp::now()).await {
            Ok(updated) => {
                let access = updated.access_token.clone();
                self.blocking_secret(move |store| save_stored_token(store, &updated))
                    .await?;
                tracing::info!("Google-Drive-Token automatisch erneuert");
                Ok(access)
            }
            Err(OAuthTokenError::InvalidGrant(msg)) => {
                self.clear_token().await;
                Err(CoreError::Provider {
                    provider: "Google Drive".to_string(),
                    message: msg,
                })
            }
            Err(OAuthTokenError::Other(err)) => Err(err),
        }
    }

    async fn ensure_access_token(&self, force_refresh: bool) -> Result<String, CoreError> {
        let creds = self.load_credentials()?;
        let token = self
            .blocking_secret(|store| Ok(load_stored_token(store)))
            .await?
            .ok_or_else(not_connected_error)?;

        if !force_refresh && token.is_access_token_fresh(Timestamp::now()) {
            return Ok(token.access_token);
        }
        let Some(refresh_token) = token.refresh_token.filter(|r| !r.trim().is_empty()) else {
            self.clear_token().await;
            return Err(CoreError::Provider {
                provider: "Google Drive".to_string(),
                message: expired_unrefreshable_message(),
            });
        };
        self.perform_token_refresh(&creds, &refresh_token).await
    }

    /// Listet aktuelle PDFs sowie Google Docs/Slides/Sheets (mit genau einem 401-Refresh-Retry).
    pub async fn list_recent_files(
        &self,
        search: Option<&str>,
    ) -> Result<Vec<DriveFileItem>, CoreError> {
        let token = self.ensure_access_token(false).await?;
        match list_files(&self.http, &self.config.api_base_url, &token, search).await {
            Ok(items) => Ok(items),
            Err(DriveApiError::Unauthorized(_)) => {
                let refreshed = self.ensure_access_token(true).await?;
                list_files(&self.http, &self.config.api_base_url, &refreshed, search)
                    .await
                    .map_err(Into::into)
            }
            Err(err) => Err(err.into()),
        }
    }

    async fn fetch_and_download(
        &self,
        file_id: &str,
        access_token: &str,
    ) -> Result<DriveImportResult, DriveApiError> {
        let meta =
            fetch_file_metadata(&self.http, &self.config.api_base_url, access_token, file_id)
                .await?;
        let (final_name, bytes, exported_as_pdf) =
            download_or_export_file(&self.http, &self.config.api_base_url, access_token, &meta)
                .await?;
        let size = bytes.len() as u64;
        let (saved_name, local_path) =
            save_imported_file(&self.config.imports_dir, &meta.id, &final_name, &bytes)
                .map_err(DriveApiError::Other)?;
        tracing::info!(
            file_id = %meta.id,
            file = %saved_name,
            mime = %meta.mime_type,
            size = %size_text(size),
            exported_as_pdf,
            "Google-Drive-Datei lokal importiert"
        );
        Ok(DriveImportResult {
            file_id: meta.id,
            name: saved_name,
            local_path: local_path.display().to_string(),
            mime_type: meta.mime_type,
            exported_as_pdf,
            size,
        })
    }

    /// Importiert eine einzelne Drive-Datei (URL oder ID) nach `<imports_dir>`.
    pub async fn import_file(&self, reference: &str) -> Result<DriveImportResult, CoreError> {
        let file_id = parse_drive_id(reference)?;
        let token = self.ensure_access_token(false).await?;
        match self.fetch_and_download(&file_id, &token).await {
            Ok(result) => Ok(result),
            Err(DriveApiError::Unauthorized(_)) => {
                let refreshed = self.ensure_access_token(true).await?;
                self.fetch_and_download(&file_id, &refreshed)
                    .await
                    .map_err(Into::into)
            }
            Err(err) => Err(err.into()),
        }
    }

    /// Importiert mehrere Drive-Referenzen; Auth-/Credentials-Fehler brechen sofort ab.
    pub async fn import_files(&self, refs: &[String]) -> Result<DriveImportBatchResult, CoreError> {
        let token = self.ensure_access_token(false).await?;
        let (ids, mut errors) = collect_unique_drive_ids(refs);
        let mut imported = Vec::new();
        let mut active_token = token;
        let mut refreshed_once = false;

        for id in ids {
            let outcome = match self.fetch_and_download(&id, &active_token).await {
                Err(DriveApiError::Unauthorized(_)) if !refreshed_once => {
                    refreshed_once = true;
                    active_token = self.ensure_access_token(true).await?;
                    self.fetch_and_download(&id, &active_token).await
                }
                other => other,
            };
            match outcome {
                Ok(item) => imported.push(item),
                Err(DriveApiError::Unauthorized(msg)) => {
                    return Err(CoreError::Provider {
                        provider: "Google Drive".to_string(),
                        message: msg,
                    });
                }
                Err(DriveApiError::Other(err)) => errors.push(mask_secrets(&err.to_string())),
            }
        }
        Ok(DriveImportBatchResult { imported, errors })
    }
}
