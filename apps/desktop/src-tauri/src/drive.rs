//! Tauri-IPC-Commands und austauschbare Backend-Fassade für Google Drive (M5).

use std::path::PathBuf;
use std::sync::Arc;

use aibui_core::{
    DriveFileItem, DriveImportBatchResult, DriveService, DriveStatus, SystemSecretStore,
    XdgBrowserOpener, mask_secrets,
};
use async_trait::async_trait;
use tauri::State;

/// Schnittstelle für den Tauri-Host (in `ipc_commands.rs` durch einen Offline-Fake ersetzbar).
#[async_trait]
pub trait DriveBackend: Send + Sync {
    async fn status(&self) -> DriveStatus;
    async fn install_credentials(&self, source_path: PathBuf) -> Result<DriveStatus, String>;
    async fn connect(&self) -> Result<DriveStatus, String>;
    async fn disconnect(&self) -> Result<DriveStatus, String>;
    async fn list_files(&self, search: Option<String>) -> Result<Vec<DriveFileItem>, String>;
    async fn import_files(&self, refs: Vec<String>) -> Result<DriveImportBatchResult, String>;
}

/// Produktive Implementierung über [`DriveService`] mit GNOME Keyring und Systembrowser.
pub struct DefaultDriveBackend(Arc<DriveService<SystemSecretStore, XdgBrowserOpener>>);

impl DefaultDriveBackend {
    pub fn new(service: Arc<DriveService<SystemSecretStore, XdgBrowserOpener>>) -> Self {
        Self(service)
    }
}

#[async_trait]
impl DriveBackend for DefaultDriveBackend {
    async fn status(&self) -> DriveStatus {
        self.0.status().await
    }

    async fn install_credentials(&self, source_path: PathBuf) -> Result<DriveStatus, String> {
        let service = Arc::clone(&self.0);
        tauri::async_runtime::spawn_blocking(move || service.install_credentials_file(&source_path))
            .await
            .map_err(|err| format!("Installation von credentials.json abgebrochen: {err}"))?
            .map_err(|err| mask_secrets(&err.to_string()))
    }

    async fn connect(&self) -> Result<DriveStatus, String> {
        self.0
            .connect()
            .await
            .map_err(|err| mask_secrets(&err.to_string()))
    }

    async fn disconnect(&self) -> Result<DriveStatus, String> {
        self.0
            .disconnect()
            .await
            .map_err(|err| mask_secrets(&err.to_string()))
    }

    async fn list_files(&self, search: Option<String>) -> Result<Vec<DriveFileItem>, String> {
        self.0
            .list_recent_files(search.as_deref())
            .await
            .map_err(|err| mask_secrets(&err.to_string()))
    }

    async fn import_files(&self, refs: Vec<String>) -> Result<DriveImportBatchResult, String> {
        self.0
            .import_files(&refs)
            .await
            .map_err(|err| mask_secrets(&err.to_string()))
    }
}

/// Liefert den aktuellen Konfigurations- und Verbindungsstatus von Google Drive.
#[tauri::command]
pub async fn drive_status(drive: State<'_, Arc<dyn DriveBackend>>) -> Result<DriveStatus, String> {
    Ok(drive.status().await)
}

/// Validiert eine gewählte `credentials.json` und installiert sie unter `<config_dir>/credentials.json`.
#[tauri::command]
pub async fn drive_install_credentials(
    source_path: String,
    drive: State<'_, Arc<dyn DriveBackend>>,
) -> Result<DriveStatus, String> {
    let trimmed = source_path.trim();
    if trimmed.is_empty() {
        return Err("Bitte wähle eine gültige credentials.json-Datei aus.".to_string());
    }
    drive.install_credentials(PathBuf::from(trimmed)).await
}

/// Startet den expliziten Desktop-OAuth2-Flow (Loopback + PKCE) im Systembrowser.
#[tauri::command]
pub async fn drive_connect(drive: State<'_, Arc<dyn DriveBackend>>) -> Result<DriveStatus, String> {
    drive.connect().await
}

/// Entfernt das gespeicherte Google-Drive-OAuth2-Token aus dem Schlüsselbund.
#[tauri::command]
pub async fn drive_disconnect(
    drive: State<'_, Arc<dyn DriveBackend>>,
) -> Result<DriveStatus, String> {
    drive.disconnect().await
}

/// Listet die zuletzt geänderten PDFs sowie Google Docs/Slides/Sheets aus Google Drive.
#[tauri::command]
pub async fn drive_list_files(
    search: Option<String>,
    drive: State<'_, Arc<dyn DriveBackend>>,
) -> Result<Vec<DriveFileItem>, String> {
    drive.list_files(search).await
}

/// Importiert ausgewählte Drive-Dateien oder eingefügte Links/IDs lokal nach `<data_dir>/drive-imports/`.
#[tauri::command]
pub async fn drive_import_files(
    refs: Vec<String>,
    drive: State<'_, Arc<dyn DriveBackend>>,
) -> Result<DriveImportBatchResult, String> {
    drive.import_files(refs).await
}
