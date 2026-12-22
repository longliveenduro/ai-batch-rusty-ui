//! Lokale Ablage erzeugter Modell-Dateien (`<data_dir>/artifacts/`).
//!
//! Dateien liegen unter `<data_dir>/artifacts/<Eintrag>/<Zeile>/<Datei-ID>/<Name>`.
//! Der Ordner mit der Datei-ID trennt gleichnamige Dateien innerhalb derselben
//! Antwort und dient als Marker, dass die Datei bereits lokal gesichert wurde.
//! Im Verlauf (`JobRow.files`) steht der Pfad relativ zu `<data_dir>` mit `/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::CoreError;
use crate::logging::size_text;
use crate::records::RowFile;

/// Maximale Zeichenlänge eines einzelnen Pfadbestandteils (Dateisystem-Limit 255 Byte).
pub const MAX_ARTIFACT_PATH_PART: usize = 120;

/// Maximale Dateigröße für Inline-Vorschauen (Bilder und PDF-Schnellansicht): 25 MiB.
pub const MAX_PREVIEW_BYTES: u64 = 25 * 1024 * 1024;

const MAX_EXTENSION_CHARS: usize = 20;

/// Grobe Kategorie eines lokal gespeicherten Artefakts für Vorschau und UI-Karten.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Image,
    Pdf,
    Office,
    Other,
}

const ARTIFACT_TYPES: &[(&str, ArtifactKind, &str)] = &[
    (".png", ArtifactKind::Image, "image/png"),
    (".jpg", ArtifactKind::Image, "image/jpeg"),
    (".jpeg", ArtifactKind::Image, "image/jpeg"),
    (".webp", ArtifactKind::Image, "image/webp"),
    (".gif", ArtifactKind::Image, "image/gif"),
    (".svg", ArtifactKind::Image, "image/svg+xml"),
    (".pdf", ArtifactKind::Pdf, "application/pdf"),
    (
        ".docx",
        ArtifactKind::Office,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    (
        ".xlsx",
        ArtifactKind::Office,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    (
        ".pptx",
        ArtifactKind::Office,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
];

/// Liefert die kleingeschriebene Dateiendung inkl. Punkt (oder einen leeren String).
pub fn artifact_extension(name: &str) -> String {
    let (_, ext) = split_extension(name.trim());
    ext.to_ascii_lowercase()
}

/// Klassifiziert ein Artefakt anhand seiner Dateiendung (ohne Dateiinhalte zu lesen).
pub fn artifact_kind(name: &str) -> ArtifactKind {
    let ext = artifact_extension(name);
    ARTIFACT_TYPES
        .iter()
        .find(|(suffix, _, _)| *suffix == ext.as_str())
        .map_or(ArtifactKind::Other, |(_, kind, _)| *kind)
}

/// Liefert den MIME-Typ eines Artefakts anhand seiner Dateiendung.
pub fn artifact_mime_type(name: &str) -> &'static str {
    let ext = artifact_extension(name);
    ARTIFACT_TYPES
        .iter()
        .find(|(suffix, _, _)| *suffix == ext.as_str())
        .map_or("application/octet-stream", |(_, _, mime)| *mime)
}

/// Schreibt `bytes` atomar über eine temporäre Nachbardatei nach `target_path`.
///
/// Dateiinhalte werden niemals geloggt.
pub fn write_file_atomic(target_path: &Path, bytes: &[u8]) -> Result<u64, CoreError> {
    if target_path.as_os_str().is_empty() {
        return Err(CoreError::Validation(
            "Der Zielpfad darf nicht leer sein.".into(),
        ));
    }
    if target_path.is_dir() {
        return Err(CoreError::Validation(
            "Der Zielpfad verweist auf ein Verzeichnis.".into(),
        ));
    }
    let Some(file_name) = target_path.file_name().and_then(|s| s.to_str()) else {
        return Err(CoreError::Validation(
            "Der Zielpfad enthält keinen gültigen Dateinamen.".into(),
        ));
    };
    if let Some(parent) = target_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let tmp_name = format!(".{file_name}.{}.tmp", Uuid::new_v4().simple());
    let tmp_path = target_path.with_file_name(tmp_name);
    let write_result =
        fs::write(&tmp_path, bytes).and_then(|()| fs::rename(&tmp_path, target_path));
    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(CoreError::Io(err));
    }
    Ok(bytes.len() as u64)
}

fn unsafe_path_chars_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"[<>:"|?*\\/\x00-\x1f]+"#).expect("gültige Regex"))
}

fn split_extension(clean: &str) -> (&str, &str) {
    let Some(dot) = clean.rfind('.') else {
        return (clean, "");
    };
    if dot == 0 {
        return (clean, "");
    }
    (&clean[..dot], &clean[dot..])
}

fn truncate_keeping_extension(clean: &str, max_chars: usize) -> String {
    if clean.chars().count() <= max_chars {
        return clean.to_string();
    }
    let (stem, ext) = split_extension(clean);
    let ext_truncated: String = ext.chars().take(MAX_EXTENSION_CHARS).collect();
    let ext_len = ext_truncated.chars().count();
    let stem_budget = max_chars.saturating_sub(ext_len);
    let stem_truncated: String = stem.chars().take(stem_budget).collect();
    format!("{stem_truncated}{ext_truncated}")
}

/// Bereinigt einen von außen stammenden Namen für einen einzelnen Pfadbestandteil.
///
/// Entfernt Pfadtrenner, Steuerzeichen und Windows-unverträgliche Zeichen, kürzt
/// auf höchstens [`MAX_ARTIFACT_PATH_PART`] Zeichen (mit Erhalt der Dateiendung)
/// und fällt auf `fallback` zurück, wenn nur Leerzeichen oder Punkte übrig bleiben.
pub fn safe_part(name: &str, fallback: &str) -> String {
    let replaced = unsafe_path_chars_regex().replace_all(name, "-");
    let trimmed = replaced.trim();
    let clean = truncate_keeping_extension(trimmed, MAX_ARTIFACT_PATH_PART);
    if clean.trim_matches('.').is_empty() {
        fallback.to_string()
    } else {
        clean
    }
}

/// Speicher für lokal gesicherte Modell-Artefakte unter `<data_dir>/artifacts/`.
#[derive(Debug, Clone)]
pub struct ArtifactStore {
    data_dir: PathBuf,
}

impl ArtifactStore {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn artifacts_dir(&self) -> PathBuf {
        self.data_dir.join("artifacts")
    }

    /// Liefert den Zielordner `<data_dir>/artifacts/<Eintrag>/<Zeile>/<Datei-ID>`.
    pub fn artifact_folder(&self, entry_name: &str, row_key: &str, file_id: &str) -> PathBuf {
        self.artifacts_dir()
            .join(safe_part(entry_name, "eintrag"))
            .join(safe_part(row_key, "zeile"))
            .join(safe_part(file_id, "datei"))
    }

    /// Findet eine bereits lokal gesicherte Datei zu `(entry_name, row_key, file_id)`.
    pub fn saved_artifact(
        &self,
        entry_name: &str,
        row_key: &str,
        file_id: &str,
    ) -> Option<RowFile> {
        let folder = self.artifact_folder(entry_name, row_key, file_id);
        let mut files: Vec<PathBuf> = fs::read_dir(folder)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        files.sort();
        let first = files.into_iter().next()?;
        self.build_row_file(&first, file_id)
    }

    /// Speichert eine Datei atomar (temporäre Nachbardatei + `rename`) unter `artifacts/`.
    ///
    /// Dateiinhalte werden niemals geloggt – lediglich Name, Größe und ID.
    pub fn save_artifact(
        &self,
        entry_name: &str,
        row_key: &str,
        file_id: &str,
        name: &str,
        data: &[u8],
    ) -> Result<RowFile, CoreError> {
        let folder = self.artifact_folder(entry_name, row_key, file_id);
        let target = folder.join(safe_part(name, "datei"));
        let folder_name = folder
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("datei");
        let tmp_name = format!("{folder_name}.{}.tmp", Uuid::new_v4().simple());
        let tmp_path = folder.with_file_name(tmp_name);

        fs::create_dir_all(&folder)?;
        let write_result = fs::write(&tmp_path, data).and_then(|()| fs::rename(&tmp_path, &target));
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(CoreError::Io(err));
        }

        let display_name = target
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("datei");
        tracing::info!(
            file = display_name,
            size = %size_text(data.len() as u64),
            id = file_id,
            "Erzeugte Datei gesichert"
        );
        self.build_row_file(&target, file_id).ok_or_else(|| {
            CoreError::Storage("Gesicherte Artefakt-Datei konnte nicht eingelesen werden.".into())
        })
    }

    /// Löst den relativen Pfad einer [`RowFile`] sicher gegen `<data_dir>/artifacts/` auf.
    ///
    /// Verhindert Path Traversal (`..`), absolute Pfade und Symlink-Ausbrüche.
    pub fn resolve_artifact_file(&self, file: &RowFile) -> Option<PathBuf> {
        let rel = file.path.as_deref()?;
        if rel.is_empty() {
            return None;
        }
        let rel_path = Path::new(rel);
        if rel_path.is_absolute() {
            return None;
        }
        let canonical_root = self.artifacts_dir().canonicalize().ok()?;
        let canonical_file = self.data_dir.join(rel_path).canonicalize().ok()?;
        (canonical_file.is_file() && canonical_file.starts_with(&canonical_root))
            .then_some(canonical_file)
    }

    /// Liest die Bytes eines gesicherten Artefakts bis höchstens `max_bytes` sicher ein.
    pub fn read_artifact_bytes(
        &self,
        file: &RowFile,
        max_bytes: u64,
    ) -> Result<(PathBuf, Vec<u8>), CoreError> {
        let path = self.resolve_artifact_file(file).ok_or_else(|| {
            CoreError::Validation(
                "Die Artefakt-Datei fehlt oder liegt außerhalb des erlaubten Artefakt-Ordners."
                    .into(),
            )
        })?;
        let size = fs::metadata(&path)?.len();
        if size > max_bytes {
            return Err(CoreError::Validation(format!(
                "Die Datei ist für die Inline-Vorschau zu groß ({}, erlaubt bis {}).",
                size_text(size),
                size_text(max_bytes)
            )));
        }
        let bytes = fs::read(&path)?;
        Ok((path, bytes))
    }

    /// Kopiert ein gesichertes Artefakt atomar an den gewünschten Zielpfad.
    pub fn copy_artifact_to(&self, file: &RowFile, target_path: &Path) -> Result<u64, CoreError> {
        if target_path.as_os_str().is_empty() {
            return Err(CoreError::Validation(
                "Der Zielpfad darf nicht leer sein.".into(),
            ));
        }
        if target_path.is_dir() {
            return Err(CoreError::Validation(
                "Der Zielpfad verweist auf ein Verzeichnis.".into(),
            ));
        }
        let source = self.resolve_artifact_file(file).ok_or_else(|| {
            CoreError::Validation(
                "Die Artefakt-Datei fehlt oder liegt außerhalb des erlaubten Artefakt-Ordners."
                    .into(),
            )
        })?;
        if target_path.canonicalize().ok().as_deref() == Some(source.as_path()) {
            return Err(CoreError::Validation(
                "Die Quelle kann nicht mit sich selbst überschrieben werden.".into(),
            ));
        }
        let bytes = fs::read(&source)?;
        write_file_atomic(target_path, &bytes)
    }

    /// Entfernt alle gespeicherten Artefakte eines Jobs.
    ///
    /// Dateisystemfehler werden lediglich protokolliert, damit das Löschen des
    /// Verlaufseintrags nicht blockiert wird.
    pub fn remove_artifacts(&self, entry_name: &str) {
        let folder = self.artifacts_dir().join(safe_part(entry_name, "eintrag"));
        if !folder.is_dir() {
            return;
        }
        if let Err(err) = fs::remove_dir_all(&folder) {
            tracing::warn!(
                entry = entry_name,
                error = %err,
                "Erzeugte Dateien ließen sich nicht löschen"
            );
        }
    }

    fn build_row_file(&self, path: &Path, file_id: &str) -> Option<RowFile> {
        let rel = path.strip_prefix(&self.data_dir).ok()?;
        let rel_posix = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let size = fs::metadata(path).ok()?.len();
        let name = path.file_name()?.to_string_lossy().into_owned();
        Some(RowFile {
            id: file_id.to_string(),
            name: Some(name),
            path: Some(rel_posix),
            size: Some(size),
            error: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_part_replaces_unsafe_chars_and_preserves_unicode() {
        assert_eq!(safe_part("Bericht.xlsx", "fallback"), "Bericht.xlsx");
        assert_eq!(
            safe_part("Übersicht für Q3.pdf", "fallback"),
            "Übersicht für Q3.pdf"
        );
        assert_eq!(safe_part("a/b\\c", "fallback"), "a-b-c");
        assert_eq!(
            safe_part("../../etc/passwd", "fallback"),
            "..-..-etc-passwd"
        );
        assert_eq!(safe_part("x<>:\"|?*y", "fallback"), "x-y");
        assert_eq!(safe_part("tab\tname", "fallback"), "tab-name");
        assert_eq!(safe_part("batches/abc123", "fallback"), "batches-abc123");
    }

    #[test]
    fn safe_part_rejects_empty_and_dot_only_names() {
        for bad in ["", " ", "   ", ".", "..", "..."] {
            assert_eq!(safe_part(bad, "fallback"), "fallback");
        }
    }

    #[test]
    fn safe_part_truncates_long_utf8_names_keeping_extension() {
        let long = format!("{}.xlsx", "ä".repeat(300));
        let cut = safe_part(&long, "x");
        assert_eq!(cut.chars().count(), MAX_ARTIFACT_PATH_PART);
        assert!(cut.ends_with("ä.xlsx"));

        let huge_ext = format!("{}.{}", "b".repeat(200), "e".repeat(50));
        let cut_ext = safe_part(&huge_ext, "x");
        assert_eq!(cut_ext.chars().count(), MAX_ARTIFACT_PATH_PART);
        assert!(cut_ext.starts_with('b'));
    }

    #[test]
    fn save_find_resolve_and_remove_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path());

        let saved = store
            .save_artifact("batches/abc123", "prompt-1", "file_a", "bild-1.png", b"PNG")
            .unwrap();
        assert_eq!(saved.id, "file_a");
        assert_eq!(saved.name.as_deref(), Some("bild-1.png"));
        assert_eq!(saved.size, Some(3));
        assert_eq!(
            saved.path.as_deref(),
            Some("artifacts/batches-abc123/prompt-1/file_a/bild-1.png")
        );

        let found = store
            .saved_artifact("batches/abc123", "prompt-1", "file_a")
            .unwrap();
        assert_eq!(found, saved);
        assert!(
            store
                .saved_artifact("batches/abc123", "prompt-1", "file_b")
                .is_none()
        );

        let resolved = store.resolve_artifact_file(&saved).unwrap();
        assert_eq!(fs::read(resolved).unwrap(), b"PNG");

        // Keine temporären Dateien zurückgelassen
        let entries: Vec<_> = fs::read_dir(store.artifacts_dir().join("batches-abc123/prompt-1"))
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);

        // Zwei Dateien mit gleichem Namen bleiben durch IDs getrennt
        let second = store
            .save_artifact(
                "batches/abc123",
                "prompt-1",
                "file_b",
                "bild-1.png",
                b"JPG!",
            )
            .unwrap();
        assert_ne!(saved.path, second.path);

        store.remove_artifacts("batches/abc123");
        assert!(!store.artifacts_dir().join("batches-abc123").exists());
    }

    #[test]
    fn resolve_artifact_file_blocks_traversal_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let outside_dir = dir.path().join("outside");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let secret = outside_dir.join("geheim.txt");
        fs::write(&secret, b"secret").unwrap();
        fs::write(data_dir.join("db.sqlite"), b"db").unwrap();

        let store = ArtifactStore::new(&data_dir);
        let valid = store
            .save_artifact("entry", "prompt-1", "id-1", "ok.txt", b"ok")
            .unwrap();

        for hostile in [
            "db.sqlite",
            "artifacts/../db.sqlite",
            "../outside/geheim.txt",
            "artifacts/../../outside/geheim.txt",
            secret.to_str().unwrap(),
            "artifacts",
        ] {
            let fake = RowFile {
                id: "x".to_string(),
                name: None,
                path: Some(hostile.to_string()),
                size: None,
                error: None,
            };
            assert!(
                store.resolve_artifact_file(&fake).is_none(),
                "Pfad hätte abgelehnt werden müssen: {hostile}"
            );
        }

        assert!(store.resolve_artifact_file(&valid).is_some());

        #[cfg(unix)]
        {
            let target = data_dir.join(valid.path.as_deref().unwrap());
            fs::remove_file(&target).unwrap();
            std::os::unix::fs::symlink(&secret, &target).unwrap();
            assert!(store.resolve_artifact_file(&valid).is_none());
        }
    }

    #[test]
    fn classifies_artifact_extensions_and_mime_types() {
        assert_eq!(artifact_extension("Bericht.PDF"), ".pdf");
        assert_eq!(artifact_extension("ohne_endung"), "");
        assert_eq!(artifact_extension(".hidden"), "");

        for img in ["a.png", "b.JPG", "c.jpeg", "d.webp", "e.gif", "f.svg"] {
            assert_eq!(artifact_kind(img), ArtifactKind::Image);
        }
        assert_eq!(artifact_mime_type("f.SVG"), "image/svg+xml");
        assert_eq!(artifact_mime_type("b.JPG"), "image/jpeg");
        assert_eq!(artifact_kind("report.pdf"), ArtifactKind::Pdf);
        assert_eq!(artifact_mime_type("report.pdf"), "application/pdf");

        assert_eq!(artifact_kind("doc.docx"), ArtifactKind::Office);
        assert_eq!(artifact_kind("sheet.xlsx"), ArtifactKind::Office);
        assert_eq!(artifact_kind("deck.pptx"), ArtifactKind::Office);
        assert_eq!(artifact_kind("notes.txt"), ArtifactKind::Other);
        assert_eq!(artifact_mime_type("notes.txt"), "application/octet-stream");
    }

    #[test]
    fn write_file_atomic_creates_parent_and_rejects_invalid_targets() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("sub/dir/export.md");
        assert_eq!(write_file_atomic(&nested, b"# Hallo").unwrap(), 7);
        assert_eq!(fs::read(&nested).unwrap(), b"# Hallo");

        let entries: Vec<_> = fs::read_dir(nested.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);

        assert!(write_file_atomic(Path::new(""), b"x").is_err());
        assert!(write_file_atomic(dir.path(), b"x").is_err());
        assert!(write_file_atomic(Path::new("/"), b"x").is_err());
    }

    #[test]
    fn read_and_copy_artifact_enforce_limits_and_path_safety() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let outside_dir = dir.path().join("outside");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let secret = outside_dir.join("geheim.txt");
        fs::write(&secret, b"secret").unwrap();

        let store = ArtifactStore::new(&data_dir);
        let saved = store
            .save_artifact("batches/1", "prompt-1", "img1", "plot.png", b"PNGDATA")
            .unwrap();

        let (resolved, bytes) = store.read_artifact_bytes(&saved, 100).unwrap();
        assert_eq!(bytes, b"PNGDATA");
        assert!(store.read_artifact_bytes(&saved, 3).is_err());

        let dest = outside_dir.join("copied/plot.png");
        assert_eq!(store.copy_artifact_to(&saved, &dest).unwrap(), 7);
        assert_eq!(fs::read(&dest).unwrap(), b"PNGDATA");

        // Selbstüberschreibung, Verzeichnis, leerer Pfad und Path Traversal ablehnen
        assert!(store.copy_artifact_to(&saved, &resolved).is_err());
        assert!(store.copy_artifact_to(&saved, &outside_dir).is_err());
        assert!(store.copy_artifact_to(&saved, Path::new("")).is_err());

        let hostile = RowFile {
            id: "evil".to_string(),
            name: Some("geheim.txt".to_string()),
            path: Some("../outside/geheim.txt".to_string()),
            size: None,
            error: None,
        };
        assert!(store.read_artifact_bytes(&hostile, 100).is_err());
        assert!(
            store
                .copy_artifact_to(&hostile, &outside_dir.join("leak.txt"))
                .is_err()
        );

        #[cfg(unix)]
        {
            fs::remove_file(&resolved).unwrap();
            std::os::unix::fs::symlink(&secret, &resolved).unwrap();
            assert!(store.read_artifact_bytes(&saved, 100).is_err());
            assert!(
                store
                    .copy_artifact_to(&saved, &outside_dir.join("leak-sym.txt"))
                    .is_err()
            );
        }
    }
}
