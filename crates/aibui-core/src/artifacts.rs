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
use uuid::Uuid;

use crate::CoreError;
use crate::logging::size_text;
use crate::records::RowFile;

/// Maximale Zeichenlänge eines einzelnen Pfadbestandteils (Dateisystem-Limit 255 Byte).
pub const MAX_ARTIFACT_PATH_PART: usize = 120;

const MAX_EXTENSION_CHARS: usize = 20;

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
}
