//! Lokale Erkennung bereits heruntergeladener `credentials.json`- / `client_secret*.json`-Dateien.
//!
//! Durchsucht gezielt bekannte Standardordner flach (nicht rekursiv), prüft Größe und
//! Desktop-OAuth2-Struktur (`"installed"`) und gibt niemals `client_secret` zurück.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use directories::UserDirs;
use serde::{Deserialize, Serialize};

use crate::drive::credentials::{masked_client_id, parse_credentials_json};

/// Maximale Dateigröße für geprüfte OAuth2-JSON-Dateien (64 KiB).
pub const MAX_CREDENTIAL_FILE_BYTES: u64 = 64 * 1024;

/// Maximale Anzahl zurückgegebener Kandidaten in der Vorschlagsliste.
pub const MAX_DISCOVERED_CANDIDATES: usize = 10;

/// Ein Suchordner für lokale Google-Drive-OAuth2-Dateien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryRoot {
    pub dir: PathBuf,
    pub label: String,
    pub exact_file: Option<String>,
}

/// Metadaten eines erkannten Desktop-OAuth2-Kandidaten (strikt ohne `client_secret`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DriveCredentialCandidate {
    pub path: String,
    pub file_name: String,
    pub source_label: String,
    pub client_id_preview: String,
    pub project_id: Option<String>,
    pub modified_secs: Option<u64>,
}

fn push_root(roots: &mut Vec<DiscoveryRoot>, dir: PathBuf, label: &str, exact_file: Option<&str>) {
    roots.push(DiscoveryRoot {
        dir,
        label: label.to_string(),
        exact_file: exact_file.map(ToOwned::to_owned),
    });
}

/// Ermittelt die Standard-Suchordner (`Downloads`, `Dokumente`, `ai-batch-ui`).
pub fn default_discovery_roots() -> Vec<DiscoveryRoot> {
    let mut roots = Vec::new();
    if let Some(user_dirs) = UserDirs::new() {
        if let Some(downloads) = user_dirs.download_dir() {
            push_root(&mut roots, downloads.to_path_buf(), "Downloads", None);
        }
        if let Some(docs) = user_dirs.document_dir() {
            push_root(&mut roots, docs.to_path_buf(), "Dokumente", None);
        }
    }
    if let Some(legacy_home) = std::env::var("AI_BATCH_UI_HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        push_root(
            &mut roots,
            PathBuf::from(legacy_home).join("conf"),
            "ai-batch-ui",
            Some("credentials.json"),
        );
    }
    if let Some(user_dirs) = UserDirs::new() {
        push_root(
            &mut roots,
            user_dirs.home_dir().join(".config").join("ai-batch-ui"),
            "ai-batch-ui",
            Some("credentials.json"),
        );
    }
    roots
}

fn matches_candidate_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower == "credentials.json" || (lower.starts_with("client_secret") && lower.ends_with(".json"))
}

fn collect_root_files(root: &DiscoveryRoot) -> Vec<PathBuf> {
    if let Some(exact) = &root.exact_file {
        return vec![root.dir.join(exact)];
    }
    let Ok(entries) = fs::read_dir(&root.dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(matches_candidate_name)
        })
        .collect()
}

fn inspect_candidate(
    path: &Path,
    source_label: &str,
    allow_http_uris: bool,
) -> Option<DriveCredentialCandidate> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CREDENTIAL_FILE_BYTES {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    let creds = parse_credentials_json(&raw, allow_http_uris).ok()?;
    let file_name = path.file_name()?.to_str()?.to_string();
    let modified_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    Some(DriveCredentialCandidate {
        path: path.display().to_string(),
        file_name,
        source_label: source_label.to_string(),
        client_id_preview: masked_client_id(&creds.client_id),
        project_id: creds.project_id,
        modified_secs,
    })
}

fn canonical_or_self(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Sucht flach in `roots` nach gültigen Desktop-OAuth2-JSON-Dateien (ohne `client_secret`).
pub fn discover_credential_candidates(
    roots: &[DiscoveryRoot],
    exclude_path: Option<&Path>,
    allow_http_uris: bool,
) -> Vec<DriveCredentialCandidate> {
    let excluded = exclude_path.map(canonical_or_self);
    let mut seen = HashSet::new();
    let mut found = Vec::new();

    for root in roots {
        for path in collect_root_files(root) {
            let key = canonical_or_self(&path);
            if excluded.as_ref() == Some(&key) || !seen.insert(key) {
                continue;
            }
            if let Some(candidate) = inspect_candidate(&path, &root.label, allow_http_uris) {
                found.push(candidate);
            }
        }
    }

    found.sort_by(|a, b| {
        b.modified_secs
            .cmp(&a.modified_secs)
            .then_with(|| a.path.cmp(&b.path))
    });
    found.truncate(MAX_DISCOVERED_CANDIDATES);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID_DESKTOP: &str = r#"{
        "installed": {
            "client_id": "1234567890-desktop.apps.googleusercontent.com",
            "project_id": "demo-proj",
            "client_secret": "GOCSPX-NeverExposeThisSecret"
        }
    }"#;

    #[test]
    fn discovers_only_valid_desktop_clients_without_leaking_secret() {
        let tmp = tempfile::tempdir().unwrap();
        let downloads = tmp.path().join("Downloads");
        let legacy = tmp.path().join("ai-batch-ui");
        let active = tmp.path().join("active/credentials.json");
        fs::create_dir_all(&downloads).unwrap();
        fs::create_dir_all(&legacy).unwrap();
        fs::create_dir_all(active.parent().unwrap()).unwrap();

        let good_dl = downloads.join("client_secret_123.apps.googleusercontent.com.json");
        fs::write(&good_dl, VALID_DESKTOP).unwrap();
        fs::write(
            downloads.join("client_secret_web.json"),
            r#"{"web":{"client_id":"w","client_secret":"s"}}"#,
        )
        .unwrap();
        fs::write(downloads.join("kaputt_client_secret.json"), "not json").unwrap();
        fs::write(downloads.join("client_secret_kaputt.json"), "{kaputt").unwrap();
        fs::write(downloads.join("other.json"), VALID_DESKTOP).unwrap();
        let oversized = format!(
            "{VALID_DESKTOP}{}",
            " ".repeat(MAX_CREDENTIAL_FILE_BYTES as usize)
        );
        fs::write(downloads.join("client_secret_huge.json"), oversized).unwrap();

        // Unterordner dürfen nicht rekursiv durchsucht werden.
        let nested = downloads.join("sub");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("credentials.json"), VALID_DESKTOP).unwrap();

        let legacy_file = legacy.join("credentials.json");
        fs::write(&legacy_file, VALID_DESKTOP).unwrap();
        fs::write(&active, VALID_DESKTOP).unwrap();

        let roots = vec![
            DiscoveryRoot {
                dir: downloads.clone(),
                label: "Downloads".to_string(),
                exact_file: None,
            },
            DiscoveryRoot {
                dir: legacy,
                label: "ai-batch-ui".to_string(),
                exact_file: Some("credentials.json".to_string()),
            },
            DiscoveryRoot {
                dir: active.parent().unwrap().to_path_buf(),
                label: "Aktiv".to_string(),
                exact_file: Some("credentials.json".to_string()),
            },
            // Doppelter Root wird dedupliziert.
            DiscoveryRoot {
                dir: downloads,
                label: "Duplikat".to_string(),
                exact_file: None,
            },
        ];

        let candidates = discover_credential_candidates(&roots, Some(&active), false);
        assert_eq!(candidates.len(), 2);
        let serialized = serde_json::to_string(&candidates).unwrap();
        assert!(!serialized.contains("GOCSPX-NeverExposeThisSecret"));
        assert!(candidates.iter().any(|c| c.source_label == "Downloads"));
        assert!(candidates.iter().any(|c| c.source_label == "ai-batch-ui"));
        assert!(candidates.iter().all(|c| c.client_id_preview.contains('…')));
    }
}
