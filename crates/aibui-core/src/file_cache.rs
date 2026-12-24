//! Lokaler SHA-256-Datei-Upload-Cache mit TTL-Prüfung und automatischem Re-Upload.
//!
//! Identische Dateiinhalte werden je Anbieter nur einmal hochgeladen, solange
//! der gespeicherte Eintrag gültig ist, die geforderte Mindest-Restlaufzeit
//! einhält und (sofern geprüft) beim Anbieter weiterhin existiert.

use std::fmt::Write as _;
use std::future::Future;
use std::sync::{Arc, Mutex};

use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};

use crate::CoreError;
use crate::logging::size_text;
use crate::provider::{Provider, UploadedFile};
use crate::storage::JobStore;

/// Typische Aufbewahrungsdauer hochgeladener Dateien bei der Gemini Files API.
pub const GEMINI_FILE_TTL: SignedDuration = SignedDuration::from_hours(48);

/// Standard-TTL hochgeladener Dateien bei der OpenAI Files API (3 Tage).
pub const OPENAI_FILE_TTL: SignedDuration = SignedDuration::from_hours(72);

/// Standard-TTL hochgeladener Dateien bei der Anthropic Files API (3 Tage).
pub const CLAUDE_FILE_TTL: SignedDuration = SignedDuration::from_hours(72);

/// Mindest-Restlaufzeit für Claude-Dateien (Batch kann bis zu 24 h laufen).
pub const CLAUDE_FILE_MIN_REMAINING: SignedDuration = SignedDuration::from_hours(26);

/// Berechnet den SHA-256-Hash eines Byte-Puffers als 64-stelligen Hex-String.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Persistierter Cache-Eintrag einer beim Anbieter hochgeladenen Datei.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedFile {
    pub provider: Provider,
    pub sha256: String,
    pub remote_file_id: String,
    pub mime_type: String,
    pub original_name: String,
    pub created_at: Timestamp,
    pub expires_at: Option<Timestamp>,
}

impl CachedFile {
    /// Prüft, ob der Eintrag zum Zeitpunkt `now` noch mindestens `min_remaining` gültig ist.
    pub fn is_valid_at(&self, now: Timestamp, min_remaining: SignedDuration) -> bool {
        if self.remote_file_id.trim().is_empty() {
            return false;
        }
        let Some(expires_at) = self.expires_at else {
            return true;
        };
        if min_remaining <= SignedDuration::ZERO {
            expires_at > now
        } else {
            expires_at.duration_since(now) >= min_remaining
        }
    }

    /// Wandelt den Cache-Eintrag in eine [`UploadedFile`]-Referenz um.
    pub fn to_uploaded_file(&self, original_name_override: Option<&str>) -> UploadedFile {
        UploadedFile {
            id: self.remote_file_id.clone(),
            original_name: original_name_override
                .unwrap_or(&self.original_name)
                .to_string(),
            mime_type: self.mime_type.clone(),
            sha256: self.sha256.clone(),
        }
    }
}

/// Rückmeldung eines erfolgreichen Remote-Uploads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadReceipt {
    pub remote_file_id: String,
    pub expires_at: Option<Timestamp>,
}

/// Eingabedaten für einen gecachten Datei-Upload.
pub struct FileUploadRequest<'a> {
    pub provider: Provider,
    pub original_name: &'a str,
    pub mime_type: &'a str,
    pub bytes: &'a [u8],
    pub min_remaining_ttl: SignedDuration,
}

/// Speicher-Schnittstelle für den Datei-Upload-Cache (SQLite oder Test-Double).
pub trait FileCacheStore: Send + Sync {
    fn get_cached_file(
        &self,
        provider: Provider,
        sha256: &str,
    ) -> Result<Option<CachedFile>, CoreError>;

    fn put_cached_file(&self, entry: &CachedFile) -> Result<(), CoreError>;

    fn delete_cached_file(&self, provider: Provider, sha256: &str) -> Result<bool, CoreError>;

    fn prune_expired_files(&self, now: Timestamp) -> Result<usize, CoreError>;
}

/// Thread-sicherer Adapter auf einen geteilten SQLite-[`JobStore`] für Tokio-Tasks.
#[derive(Clone)]
pub struct SharedJobStoreCache {
    store: Arc<Mutex<JobStore>>,
}

impl SharedJobStoreCache {
    pub fn new(store: Arc<Mutex<JobStore>>) -> Self {
        Self { store }
    }

    fn lock_store(&self) -> Result<std::sync::MutexGuard<'_, JobStore>, CoreError> {
        self.store
            .lock()
            .map_err(|_| CoreError::Storage("Interner Sperrfehler beim Datei-Cache.".to_string()))
    }
}

impl FileCacheStore for SharedJobStoreCache {
    fn get_cached_file(
        &self,
        provider: Provider,
        sha256: &str,
    ) -> Result<Option<CachedFile>, CoreError> {
        self.lock_store()?.get_cached_file(provider, sha256)
    }

    fn put_cached_file(&self, entry: &CachedFile) -> Result<(), CoreError> {
        self.lock_store()?.put_cached_file(entry)
    }

    fn delete_cached_file(&self, provider: Provider, sha256: &str) -> Result<bool, CoreError> {
        self.lock_store()?.delete_cached_file(provider, sha256)
    }

    fn prune_expired_files(&self, now: Timestamp) -> Result<usize, CoreError> {
        self.lock_store()?.prune_expired_files(now)
    }
}

async fn try_reuse_cached_file<S, Verify, VerifyFut>(
    store: &S,
    req: &FileUploadRequest<'_>,
    sha256: &str,
    now: Timestamp,
    verify_remote: Verify,
) -> Result<Option<UploadedFile>, CoreError>
where
    S: FileCacheStore,
    Verify: FnOnce(&CachedFile) -> VerifyFut,
    VerifyFut: Future<Output = bool>,
{
    let Some(cached) = store.get_cached_file(req.provider, sha256)? else {
        return Ok(None);
    };

    if !cached.is_valid_at(now, req.min_remaining_ttl) {
        tracing::info!(
            provider = req.provider.display_name(),
            file = req.original_name,
            remote_id = %cached.remote_file_id,
            "Datei-Cache-Eintrag abgelaufen oder Restlaufzeit zu kurz – erneuter Upload"
        );
        store.delete_cached_file(req.provider, sha256)?;
        return Ok(None);
    }

    if !verify_remote(&cached).await {
        tracing::info!(
            provider = req.provider.display_name(),
            file = req.original_name,
            remote_id = %cached.remote_file_id,
            "Datei-Cache-Eintrag beim Anbieter nicht mehr verfügbar – erneuter Upload"
        );
        store.delete_cached_file(req.provider, sha256)?;
        return Ok(None);
    }

    tracing::info!(
        provider = req.provider.display_name(),
        file = req.original_name,
        remote_id = %cached.remote_file_id,
        "Datei-Cache-Treffer – Upload übersprungen"
    );
    Ok(Some(cached.to_uploaded_file(Some(req.original_name))))
}

/// Liefert eine gültige Remote-Datei-ID aus dem Cache oder führt einen Upload aus.
///
/// Dateiinhalte werden niemals geloggt – lediglich Anbieter, Dateiname, MIME-Typ,
/// Dateigröße und Remote-ID.
pub async fn get_or_upload_file<S, Verify, VerifyFut, Upload, UploadFut>(
    store: &S,
    req: FileUploadRequest<'_>,
    now: Timestamp,
    verify_remote: Verify,
    upload: Upload,
) -> Result<UploadedFile, CoreError>
where
    S: FileCacheStore,
    Verify: FnOnce(&CachedFile) -> VerifyFut,
    VerifyFut: Future<Output = bool>,
    Upload: FnOnce() -> UploadFut,
    UploadFut: Future<Output = Result<UploadReceipt, CoreError>>,
{
    let sha256 = sha256_hex(req.bytes);
    if let Some(reused) = try_reuse_cached_file(store, &req, &sha256, now, verify_remote).await? {
        return Ok(reused);
    }

    let size = size_text(req.bytes.len() as u64);
    tracing::info!(
        provider = req.provider.display_name(),
        file = req.original_name,
        mime = req.mime_type,
        size = %size,
        "Lade Datei hoch"
    );

    let receipt = upload().await?;
    let entry = CachedFile {
        provider: req.provider,
        sha256,
        remote_file_id: receipt.remote_file_id,
        mime_type: req.mime_type.to_string(),
        original_name: req.original_name.to_string(),
        created_at: now,
        expires_at: receipt.expires_at,
    };
    store.put_cached_file(&entry)?;

    tracing::info!(
        provider = req.provider.display_name(),
        file = req.original_name,
        remote_id = %entry.remote_file_id,
        "Datei-Upload im Cache gespeichert"
    );
    Ok(entry.to_uploaded_file(None))
}

/// Vereinfachte Variante von [`get_or_upload_file`] ohne zusätzliche Remote-Prüfung.
pub async fn get_or_upload_file_simple<S, Upload, UploadFut>(
    store: &S,
    req: FileUploadRequest<'_>,
    now: Timestamp,
    upload: Upload,
) -> Result<UploadedFile, CoreError>
where
    S: FileCacheStore,
    Upload: FnOnce() -> UploadFut,
    UploadFut: Future<Output = Result<UploadReceipt, CoreError>>,
{
    get_or_upload_file(store, req, now, |_| async { true }, upload).await
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    fn test_cache() -> SharedJobStoreCache {
        let store = JobStore::open_in_memory().expect("In-Memory SQLite");
        SharedJobStoreCache::new(Arc::new(Mutex::new(store)))
    }

    fn t(hour: i8) -> Timestamp {
        jiff::tz::Offset::UTC
            .to_timestamp(jiff::civil::date(2026, 12, 19).at(hour, 0, 0, 0))
            .expect("gültiger Test-Zeitstempel")
    }

    fn req<'a>(
        provider: Provider,
        name: &'a str,
        bytes: &'a [u8],
        min_remaining_ttl: SignedDuration,
    ) -> FileUploadRequest<'a> {
        FileUploadRequest {
            provider,
            original_name: name,
            mime_type: "application/pdf",
            bytes,
            min_remaining_ttl,
        }
    }

    #[test]
    fn sha256_hex_matches_known_test_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn cache_hit_skips_duplicate_upload_and_isolates_providers() {
        let cache = test_cache();
        let uploads = Arc::new(AtomicUsize::new(0));
        let data = b"%PDF-identisch";

        let upload_fn = |id: &'static str, expires_at| {
            let counter = uploads.clone();
            move || async move {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(UploadReceipt {
                    remote_file_id: id.to_string(),
                    expires_at,
                })
            }
        };

        let first = get_or_upload_file_simple(
            &cache,
            req(Provider::Gemini, "a.pdf", data, SignedDuration::ZERO),
            t(10),
            upload_fn("files/g-1", Some(t(10) + GEMINI_FILE_TTL)),
        )
        .await
        .unwrap();
        let second = get_or_upload_file_simple(
            &cache,
            req(Provider::Gemini, "kopie.pdf", data, SignedDuration::ZERO),
            t(11),
            upload_fn("files/g-2", Some(t(11) + GEMINI_FILE_TTL)),
        )
        .await
        .unwrap();
        let openai = get_or_upload_file_simple(
            &cache,
            req(Provider::OpenAi, "a.pdf", data, SignedDuration::ZERO),
            t(11),
            upload_fn("file-oa-1", Some(t(11) + OPENAI_FILE_TTL)),
        )
        .await
        .unwrap();

        assert_eq!(first.id, "files/g-1");
        assert_eq!(second.id, "files/g-1");
        assert_eq!(second.original_name, "kopie.pdf");
        assert_eq!(openai.id, "file-oa-1");
        assert_eq!(uploads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn expired_and_low_remaining_ttl_entries_trigger_reupload() {
        let cache = test_cache();
        let data = b"%PDF-ttl-check";
        let now = t(12);

        // Ablauf genau erreicht -> Re-Upload.
        let initial = get_or_upload_file_simple(
            &cache,
            req(Provider::OpenAi, "d.pdf", data, SignedDuration::ZERO),
            now,
            || async {
                Ok(UploadReceipt {
                    remote_file_id: "file-old".to_string(),
                    expires_at: Some(now + SignedDuration::from_hours(2)),
                })
            },
        )
        .await
        .unwrap();
        assert_eq!(initial.id, "file-old");

        let reuploaded = get_or_upload_file_simple(
            &cache,
            req(Provider::OpenAi, "d.pdf", data, SignedDuration::ZERO),
            now + SignedDuration::from_hours(2),
            || async {
                Ok(UploadReceipt {
                    remote_file_id: "file-new".to_string(),
                    expires_at: Some(now + OPENAI_FILE_TTL),
                })
            },
        )
        .await
        .unwrap();
        assert_eq!(reuploaded.id, "file-new");

        // Claude-Mindestrestlaufzeit: 27 h trifft Cache, 20 h lädt neu.
        get_or_upload_file_simple(
            &cache,
            req(Provider::Claude, "c.pdf", data, CLAUDE_FILE_MIN_REMAINING),
            now,
            || async {
                Ok(UploadReceipt {
                    remote_file_id: "file-claude-1".to_string(),
                    expires_at: Some(now + SignedDuration::from_hours(27)),
                })
            },
        )
        .await
        .unwrap();

        let hit = get_or_upload_file_simple(
            &cache,
            req(Provider::Claude, "c.pdf", data, CLAUDE_FILE_MIN_REMAINING),
            now,
            || async { panic!("Cache-Treffer erwartet bei 27 h Restlaufzeit") },
        )
        .await
        .unwrap();
        assert_eq!(hit.id, "file-claude-1");

        let refreshed = get_or_upload_file_simple(
            &cache,
            req(Provider::Claude, "c.pdf", data, CLAUDE_FILE_MIN_REMAINING),
            now + SignedDuration::from_hours(7),
            || async {
                Ok(UploadReceipt {
                    remote_file_id: "file-claude-2".to_string(),
                    expires_at: Some(now + SignedDuration::from_hours(7) + CLAUDE_FILE_TTL),
                })
            },
        )
        .await
        .unwrap();
        assert_eq!(refreshed.id, "file-claude-2");
    }

    #[tokio::test]
    async fn failed_remote_verification_triggers_reupload() {
        let cache = test_cache();
        let data = b"%PDF-remote-gone";
        let now = t(10);

        get_or_upload_file_simple(
            &cache,
            req(Provider::Gemini, "r.pdf", data, SignedDuration::ZERO),
            now,
            || async {
                Ok(UploadReceipt {
                    remote_file_id: "files/deleted".to_string(),
                    expires_at: None,
                })
            },
        )
        .await
        .unwrap();

        let refreshed = get_or_upload_file(
            &cache,
            req(Provider::Gemini, "r.pdf", data, SignedDuration::ZERO),
            now + SignedDuration::from_hours(1),
            |_| async { false },
            || async {
                Ok(UploadReceipt {
                    remote_file_id: "files/recreated".to_string(),
                    expires_at: Some(now + GEMINI_FILE_TTL),
                })
            },
        )
        .await
        .unwrap();

        assert_eq!(refreshed.id, "files/recreated");
    }

    #[test]
    fn prune_expired_files_keeps_valid_and_unbounded_entries() {
        let cache = test_cache();
        let now = t(12);

        let entries = [
            CachedFile {
                provider: Provider::Gemini,
                sha256: "expired".to_string(),
                remote_file_id: "files/1".to_string(),
                mime_type: "application/pdf".to_string(),
                original_name: "old.pdf".to_string(),
                created_at: now - SignedDuration::from_hours(72),
                expires_at: Some(now - SignedDuration::from_secs(1)),
            },
            CachedFile {
                provider: Provider::OpenAi,
                sha256: "valid".to_string(),
                remote_file_id: "file-2".to_string(),
                mime_type: "application/pdf".to_string(),
                original_name: "new.pdf".to_string(),
                created_at: now,
                expires_at: Some(now + SignedDuration::from_hours(1)),
            },
            CachedFile {
                provider: Provider::Claude,
                sha256: "forever".to_string(),
                remote_file_id: "file-3".to_string(),
                mime_type: "application/pdf".to_string(),
                original_name: "perm.pdf".to_string(),
                created_at: now,
                expires_at: None,
            },
        ];
        for entry in &entries {
            cache.put_cached_file(entry).unwrap();
        }

        let removed = cache.prune_expired_files(now).unwrap();
        assert_eq!(removed, 1);
        assert!(
            cache
                .get_cached_file(Provider::Gemini, "expired")
                .unwrap()
                .is_none()
        );
        assert!(
            cache
                .get_cached_file(Provider::OpenAi, "valid")
                .unwrap()
                .is_some()
        );
        assert!(
            cache
                .get_cached_file(Provider::Claude, "forever")
                .unwrap()
                .is_some()
        );
    }
}
