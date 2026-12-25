//! Tauri-IPC-Commands für Artefakt-Vorschau, System-App-Start, Speichern und Markdown-Export.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use aibui_core::{
    ArtifactKind, ArtifactStore, LiveChatRunner, MAX_PREVIEW_BYTES, RowFile, artifact_kind,
    artifact_mime_type, job_markdown, mask_secrets, write_file_atomic,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::AppState;
use crate::jobs::load_job_entry;

/// Öffnet einen bereits kanonisierten lokalen Dateipfad mit der Standard-Systemanwendung.
pub trait SystemOpener: Send + Sync {
    fn open_path(&self, path: &Path) -> Result<(), String>;
}

/// Produktive Implementierung über `xdg-open` (Linux), `open` (macOS) bzw. `cmd /C start` (Windows).
#[derive(Debug, Default)]
pub struct XdgSystemOpener;

impl SystemOpener for XdgSystemOpener {
    fn open_path(&self, path: &Path) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        let mut command = {
            let mut cmd = Command::new("xdg-open");
            // Kein `--` übergeben: Ubuntu-xdg-open interpretiert `--` als Dateinamen.
            // Kanonische Unix-Pfade beginnen immer mit `/`.
            cmd.arg(path);
            cmd
        };
        #[cfg(target_os = "macos")]
        let mut command = {
            let mut cmd = Command::new("open");
            cmd.arg(path);
            cmd
        };
        #[cfg(target_os = "windows")]
        let mut command = {
            let mut cmd = Command::new("cmd");
            cmd.args(["/C", "start", ""]).arg(path);
            cmd
        };

        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| {
                format!("Datei konnte nicht mit der System-App geöffnet werden: {err}")
            })?;
        Ok(())
    }
}

/// Base64-kodierte Vorschau-Nutzlast für Bilder und PDF-Schnellansichten.
#[derive(Debug, Serialize, Deserialize)]
pub struct ArtifactPreviewDto {
    pub name: String,
    pub kind: ArtifactKind,
    pub mime_type: String,
    pub size: u64,
    pub data_base64: String,
}

fn find_row_file(
    state: &AppState,
    job_name: &str,
    row_key: &str,
    file_id: &str,
) -> Result<RowFile, String> {
    let entry = load_job_entry(state, job_name)?;
    let row = entry
        .rows
        .into_iter()
        .find(|row| row.key == row_key)
        .ok_or_else(|| format!("Ergebniszeile „{row_key}“ wurde nicht gefunden."))?;
    row.files
        .into_iter()
        .find(|file| file.id == file_id)
        .ok_or_else(|| format!("Artefakt „{file_id}“ wurde nicht gefunden."))
}

fn validate_non_empty_target(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Bitte gib einen gültigen Zielpfad an.".to_string());
    }
    Ok(PathBuf::from(trimmed))
}

fn display_name_of(file: &RowFile, fallback_path: &Path) -> String {
    file.name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            fallback_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| file.id.clone())
}

/// Lädt die Rohdaten eines lokal gespeicherten Bild- oder PDF-Artefakts für die Inline-Vorschau.
#[tauri::command]
pub fn read_artifact_preview(
    job_name: String,
    row_key: String,
    file_id: String,
    state: State<'_, AppState>,
) -> Result<ArtifactPreviewDto, String> {
    let file = find_row_file(state.inner(), &job_name, &row_key, &file_id)?;
    let candidate_name = file.name.as_deref().unwrap_or(&file.id);
    let kind = artifact_kind(candidate_name);
    if !matches!(kind, ArtifactKind::Image | ArtifactKind::Pdf) {
        return Err("Für diesen Dateityp ist keine Inline-Vorschau verfügbar.".to_string());
    }
    let store = ArtifactStore::new(&state.paths.data_dir);
    let (canonical, bytes) = store
        .read_artifact_bytes(&file, MAX_PREVIEW_BYTES)
        .map_err(|err| err.to_string())?;
    let name = display_name_of(&file, &canonical);
    let resolved_kind = artifact_kind(&name);
    if !matches!(resolved_kind, ArtifactKind::Image | ArtifactKind::Pdf) {
        return Err("Für diesen Dateityp ist keine Inline-Vorschau verfügbar.".to_string());
    }
    Ok(ArtifactPreviewDto {
        mime_type: artifact_mime_type(&name).to_string(),
        size: bytes.len() as u64,
        data_base64: STANDARD.encode(&bytes),
        name,
        kind: resolved_kind,
    })
}

/// Öffnet ein lokal gespeichertes Artefakt sicher mit der Standard-Systemanwendung (`xdg-open`).
#[tauri::command]
pub fn open_artifact(
    job_name: String,
    row_key: String,
    file_id: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let file = find_row_file(state.inner(), &job_name, &row_key, &file_id)?;
    let store = ArtifactStore::new(&state.paths.data_dir);
    let canonical = store.resolve_artifact_file(&file).ok_or_else(|| {
        "Die Artefakt-Datei fehlt oder liegt außerhalb des erlaubten Artefakt-Ordners.".to_string()
    })?;
    state.opener.open_path(&canonical)
}

/// Kopiert ein lokal gespeichertes Artefakt atomar an den gewählten Zielpfad.
#[tauri::command]
pub fn save_artifact_as(
    job_name: String,
    row_key: String,
    file_id: String,
    target_path: String,
    state: State<'_, AppState>,
) -> Result<u64, String> {
    let target = validate_non_empty_target(&target_path)?;
    let file = find_row_file(state.inner(), &job_name, &row_key, &file_id)?;
    let store = ArtifactStore::new(&state.paths.data_dir);
    store
        .copy_artifact_to(&file, &target)
        .map_err(|err| err.to_string())
}

/// Exportiert einen kompletten Job als Markdown-Datei inkl. Token- und Kostenzusammenfassung.
#[tauri::command]
pub fn export_job_markdown(
    name: String,
    target_path: String,
    state: State<'_, AppState>,
) -> Result<u64, String> {
    let target = validate_non_empty_target(&target_path)?;
    let entry = load_job_entry(state.inner(), &name)?;
    let markdown = job_markdown(&state.prices, &entry);
    write_file_atomic(&target, markdown.as_bytes()).map_err(|err| err.to_string())
}

/// Lädt ein fehlgeschlagenes Claude-Artefakt gezielt nach (Keyring via `spawn_blocking`,
/// lokaler `saved_artifact`-Cache-Hit, atomares SQLite-Update & Secret-Maskierung).
#[tauri::command]
pub async fn retry_artifact_download(
    job_name: String,
    row_key: String,
    file_id: String,
    runner: State<'_, Arc<LiveChatRunner>>,
) -> Result<RowFile, String> {
    runner
        .retry_artifact_download(&job_name, &row_key, &file_id)
        .await
        .map_err(|err| mask_secrets(&err.to_string()))
}
