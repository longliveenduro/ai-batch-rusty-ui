//! Opt-in Live- & Ubuntu-Abnahmeverifikation für die Google-Drive-Integration (M5, #104).
//!
//! Alle Tests in dieser Datei tragen `#[ignore]`, damit die reguläre Offline-CI
//! (`cargo test --workspace`) deterministisch und ohne Internetzugang, API-Keys oder
//! GNOME Keyring läuft. `cargo clippy --workspace --all-targets -- -D warnings` prüft
//! diese Datei dennoch stets mit.
//!
//! Ausführung auf Ubuntu mit eingerichtetem `credentials.json` (0600), aktivem
//! Google-Drive-Token und Gemini-API-Key im GNOME Keyring:
//! ```bash
//! cargo test -p aibui-core --test drive_live -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Optionale Umgebungsvariablen:
//! - `AIBUI_DRIVE_CREDENTIALS_FILE` (Standard: `AppPaths::resolve().credentials_file`)
//! - `AIBUI_DRIVE_LIVE_PDF_REF` (URL oder Datei-ID eines Drive-PDFs)
//! - `AIBUI_DRIVE_LIVE_DOC_REF` (URL oder Datei-ID eines Google Docs)
//! - `AIBUI_DRIVE_LIVE_SLIDES_REF` (URL oder Datei-ID von Google Slides)
//! - `AIBUI_DRIVE_LIVE_SHEETS_REF` (URL oder Datei-ID von Google Sheets)
//! - `AIBUI_DRIVE_LIVE_BINARY_REF` (URL oder Datei-ID einer Nicht-PDF-Binärdatei)
//! - `AIBUI_DRIVE_LIVE_OVERSIZED_REF` (URL oder Datei-ID einer >10-MB-Workspace-Datei)
//! - `AIBUI_DRIVE_LIVE_INTERACTIVE_CONNECT=1` (erlaubt interaktiven Browser-OAuth2-Flow)
//!
//! Datenschutz: Es werden ausschließlich anonymisierte Metriken ausgegeben — niemals
//! persönliche Dateinamen, Drive-Datei-IDs, Tokens, `client_secret` oder API-Keys.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aibui_core::gemini::transport::normalize_file_resource;
use aibui_core::{
    AppPaths, BatchProvider, BrowserOpener, CoreError, DEFAULT_DRIVE_API_BASE_URL,
    DEFAULT_GEMINI_BASE_URL, DRIVE_OAUTH_KEYRING_ACCOUNT, DriveConfig, DriveFileItem,
    DriveItemKind, DriveService, FileCacheStore, GeminiLiveChatProvider, GeminiProvider,
    HttpClientConfig, InMemorySecretStore, JobStore, KeySource, LiveChatProvider, MIME_PDF,
    Provider, SecretStore, SharedJobStoreCache, StoredDriveToken, SystemSecretStore,
    XdgBrowserOpener, build_http_client, build_masked_subscriber, encode_form_body,
    load_credentials_file, mask_secrets, sha256_hex, validate_files_for_provider_with_options,
};
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use tracing::instrument::WithSubscriber;
use tracing_subscriber::fmt::MakeWriter;

const MAX_AUTO_PDF_BYTES: u64 = 25 * 1024 * 1024;
const MAX_AUTO_BINARY_BYTES: u64 = 10 * 1024 * 1024;
const PDF_MAGIC: &[u8] = b"%PDF-";
const NONEXISTENT_DRIVE_ID: &str = "11111111111111111111";
const DUMMY_INVALID_REFRESH_TOKEN: &str = "1//00-invalid-live-grant-check-token";

struct NoopBrowserOpener;

impl BrowserOpener for NoopBrowserOpener {
    fn open_url(&self, _url: &str) -> Result<(), CoreError> {
        Err(CoreError::Validation(
            "NoopBrowserOpener darf in nicht-interaktiven Live-Tests nicht aufgerufen werden."
                .to_string(),
        ))
    }
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn bytes(&self) -> Vec<u8> {
        self.0.lock().unwrap().clone()
    }
}

struct LogGuard(Arc<Mutex<Vec<u8>>>);

impl Write for LogGuard {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogBuffer {
    type Writer = LogGuard;

    fn make_writer(&'a self) -> Self::Writer {
        LogGuard(self.0.clone())
    }
}

/// Stellt am Testende (auch bei Panic) sicher, dass das aktive Token im GNOME Keyring bleibt.
struct RestoreKeyringTokenGuard {
    token_json: Option<String>,
}

impl RestoreKeyringTokenGuard {
    fn new(original_json: String) -> Self {
        Self {
            token_json: Some(original_json),
        }
    }

    fn replace(&mut self, updated_json: String) {
        self.token_json = Some(updated_json);
    }
}

impl Drop for RestoreKeyringTokenGuard {
    fn drop(&mut self) {
        if let Some(raw) = self.token_json.as_deref()
            && let Err(err) = SystemSecretStore.set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, raw)
        {
            eprintln!("WARNUNG: Google-Drive-Token konnte nicht wiederhergestellt werden: {err}");
        }
    }
}

fn optional_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty())
}

fn resolve_credentials_path() -> (PathBuf, bool) {
    if let Some(custom) = optional_env("AIBUI_DRIVE_CREDENTIALS_FILE") {
        return (PathBuf::from(custom), true);
    }
    let paths = AppPaths::resolve().expect("XDG-Pfade ermitteln");
    (paths.credentials_file, false)
}

fn build_drive_config(credentials_file: PathBuf, imports_dir: PathBuf) -> DriveConfig {
    DriveConfig {
        credentials_file,
        imports_dir,
        api_base_url: DEFAULT_DRIVE_API_BASE_URL.to_string(),
        oauth_timeout: Duration::from_secs(180),
        allow_http_uris: false,
        http_config: HttpClientConfig::default(),
        embedded_credentials: None,
        discovery_roots: None,
    }
}

fn load_live_drive_token() -> (String, StoredDriveToken) {
    let raw = SystemSecretStore
        .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
        .expect("GNOME Keyring lesen")
        .unwrap_or_else(|| {
            panic!(
                "Kein Google-Drive-Token im GNOME Keyring gefunden \
                 (service=ai-batch-rusty-ui, username={DRIVE_OAUTH_KEYRING_ACCOUNT})."
            )
        });
    let parsed: StoredDriveToken =
        serde_json::from_str(&raw).expect("Gespeichertes Google-Drive-Token parsen");
    assert!(
        !parsed.access_token.trim().is_empty(),
        "Gespeichertes access_token ist leer"
    );
    (raw, parsed)
}

fn load_live_gemini_key() -> (String, KeySource) {
    match SystemSecretStore.get_api_key(Provider::Gemini) {
        Ok(Some((key, source))) => {
            let masked = mask_secrets(&format!("token={key}"));
            assert!(
                !masked.contains(&key),
                "mask_secrets hat den echten Gemini-API-Key nicht maskiert"
            );
            (key, source)
        }
        Ok(None) => panic!(
            "Kein Gemini-API-Key gefunden. Bitte im Ubuntu-Schlüsselbund \
             (service=ai-batch-rusty-ui, username=gemini-api-key) hinterlegen \
             oder GEMINI_API_KEY setzen."
        ),
        Err(err) => panic!("Gemini-API-Key konnte nicht gelesen werden: {err}"),
    }
}

fn assert_no_secrets_in_bytes(haystack: &[u8], secrets: &[(&str, &str)], context: &str) {
    let text = String::from_utf8_lossy(haystack);
    for (label, value) in secrets {
        if value.trim().is_empty() {
            continue;
        }
        let needle = value.as_bytes();
        let found_raw = haystack.windows(needle.len()).any(|win| win == needle);
        let found_text = text.contains(value);
        assert!(
            !found_raw && !found_text,
            "Sicherheitsverstoß: Geheimnis '{label}' wurde in {context} gefunden!"
        );
    }
}

fn assert_mode_0600(path: &Path, label: &str) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .expect("Dateimetadaten lesen")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "{label} muss Dateirechte 0600 haben (gefunden: {mode:o})"
        );
    }
    #[cfg(not(unix))]
    {
        let _ = (path, label);
    }
}

fn assert_no_token_json_in(dir: &Path) {
    assert!(
        !dir.join("token.json").exists(),
        "Es darf keine Klartext-token.json in {} liegen",
        dir.display()
    );
}

fn safe_search_term(name: &str) -> Option<String> {
    name.split(|ch: char| !ch.is_ascii_alphanumeric())
        .find(|part| part.len() >= 3)
        .map(|part| part.chars().take(6).collect())
}

fn safe_extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{}", ext.to_ascii_lowercase()))
        .unwrap_or_else(|| "<ohne>".to_string())
}

#[derive(Deserialize)]
struct RawBinaryList {
    #[serde(default)]
    files: Vec<RawBinaryItem>,
}

#[derive(Deserialize)]
struct RawBinaryItem {
    id: String,
    #[serde(rename = "mimeType")]
    mime_type: String,
    size: Option<String>,
}

async fn discover_small_binary_file(
    http: &reqwest::Client,
    access_token: &str,
) -> Option<(String, String)> {
    let q = "(mimeType='text/plain' or mimeType='text/csv' or mimeType='image/png' or \
             mimeType='image/jpeg' or \
             mimeType='application/vnd.openxmlformats-officedocument.wordprocessingml.document' or \
             mimeType='application/vnd.openxmlformats-officedocument.spreadsheetml.sheet') \
             and trashed=false";
    let query = encode_form_body(&[
        ("q", q),
        ("orderBy", "modifiedTime desc"),
        ("pageSize", "10"),
        ("fields", "files(id,mimeType,size)"),
        ("supportsAllDrives", "true"),
        ("includeItemsFromAllDrives", "true"),
        ("corpora", "allDrives"),
    ]);
    let url = format!("{DEFAULT_DRIVE_API_BASE_URL}/files?{query}");
    let resp = http.get(&url).bearer_auth(access_token).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: RawBinaryList = resp.json().await.ok()?;
    parsed.files.into_iter().find_map(|item| {
        let size = item.size.as_deref().and_then(|s| s.parse::<u64>().ok())?;
        (1..=MAX_AUTO_BINARY_BYTES)
            .contains(&size)
            .then_some((item.id, item.mime_type))
    })
}

async fn cleanup_gemini_file(http: &reqwest::Client, api_key: &str, remote_file_id: &str) {
    let resource = normalize_file_resource(remote_file_id);
    if resource == "files/" {
        return;
    }
    let url = format!("{DEFAULT_GEMINI_BASE_URL}/v1beta/{resource}");
    let outcome = http
        .delete(&url)
        .header("x-goog-api-key", api_key)
        .send()
        .await;
    match outcome {
        Ok(resp) if resp.status().is_success() || resp.status().as_u16() == 404 => {
            println!(
                "[drive-live] Gemini-Cleanup HTTP {}",
                resp.status().as_u16()
            );
        }
        Ok(resp) => {
            println!(
                "[drive-live] WARNUNG: Gemini-Cleanup HTTP {}",
                resp.status().as_u16()
            );
        }
        Err(err) => {
            println!(
                "[drive-live] WARNUNG: Gemini-Cleanup fehlgeschlagen: {}",
                mask_secrets(&err.to_string())
            );
        }
    }
}

fn store_token_in_memory(store: &InMemorySecretStore, token: &StoredDriveToken) {
    let raw = serde_json::to_string(token).expect("Token serialisieren");
    store
        .set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, &raw)
        .expect("Token in InMemorySecretStore speichern");
}

fn load_token_from_memory(store: &InMemorySecretStore) -> (String, StoredDriveToken) {
    let raw = store
        .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
        .expect("InMemorySecretStore lesen")
        .expect("Token vorhanden");
    let token: StoredDriveToken = serde_json::from_str(&raw).expect("Token parsen");
    (raw, token)
}

fn assert_pdf_file(path: &str, expected_size: u64, label: &str) -> Vec<u8> {
    let bytes = fs::read(path).expect("Importierte Datei lesen");
    assert!(!bytes.is_empty(), "{label}: Datei ist leer");
    assert_eq!(
        bytes.len() as u64,
        expected_size,
        "{label}: Dateigröße stimmt nicht"
    );
    assert!(
        bytes.starts_with(PDF_MAGIC),
        "{label}: Datei beginnt nicht mit PDF-Magic (%PDF-)"
    );
    bytes
}

fn count_drive_kinds(items: &[DriveFileItem]) -> (usize, usize, usize, usize, usize) {
    let mut counts = (0usize, 0usize, 0usize, 0usize, 0usize);
    for item in items {
        match item.kind {
            DriveItemKind::Pdf => counts.0 += 1,
            DriveItemKind::GoogleDoc => counts.1 += 1,
            DriveItemKind::GoogleSlides => counts.2 += 1,
            DriveItemKind::GoogleSheets => counts.3 += 1,
            DriveItemKind::Other => counts.4 += 1,
        }
    }
    counts
}

fn find_ref_for_kind(
    env_var: &str,
    items: &[DriveFileItem],
    kind: DriveItemKind,
) -> Option<String> {
    optional_env(env_var).or_else(|| {
        items
            .iter()
            .find(|item| item.kind == kind)
            .map(|item| item.id.clone())
    })
}

async fn check_workspace_export(
    service: &DriveService<SystemSecretStore, NoopBrowserOpener>,
    label: &str,
    env_var: &str,
    items: &[DriveFileItem],
    kind: DriveItemKind,
) -> Option<(String, String, Vec<u8>)> {
    let reference = find_ref_for_kind(env_var, items, kind)?;
    let started = Instant::now();
    let res = service
        .import_file(&reference)
        .await
        .unwrap_or_else(|err| panic!("{label}-PDF-Export fehlgeschlagen: {err}"));
    let elapsed = started.elapsed();
    assert!(
        res.exported_as_pdf,
        "{label}: exported_as_pdf muss true sein"
    );
    assert!(
        res.name.to_ascii_lowercase().ends_with(".pdf"),
        "{label}: exportierter Name muss auf .pdf enden"
    );
    let bytes = assert_pdf_file(&res.local_path, res.size, label);
    let sha_prefix = &sha256_hex(&bytes)[..12];
    println!(
        "[drive-live] Export {label}: mime={} size={} B exported=true sha256={}… elapsed={elapsed:.2?}",
        res.mime_type, res.size, sha_prefix
    );
    Some((res.name, res.local_path, bytes))
}

async fn check_gemini_upload_and_cache(
    gemini_batch: &GeminiProvider,
    gemini_live: &GeminiLiveChatProvider,
    cache: &SharedJobStoreCache,
    label: &str,
    filename: &str,
    bytes: &[u8],
) -> String {
    let expected_sha = sha256_hex(bytes);
    let started_first = Instant::now();
    let first = BatchProvider::upload_file(gemini_batch, filename, bytes, MIME_PDF)
        .await
        .unwrap_or_else(|err| panic!("Gemini-Batch-Upload ({label}) fehlgeschlagen: {err}"));
    let first_elapsed = started_first.elapsed();
    assert!(
        first.id.starts_with("files/") || first.id.contains("/files/"),
        "{label}: unerwartete Gemini-File-ID"
    );
    assert_eq!(first.sha256, expected_sha, "{label}: SHA-256-Abweichung");
    assert!(
        cache
            .get_cached_file(Provider::Gemini, &expected_sha)
            .expect("Cache lesen")
            .is_some(),
        "{label}: Eintrag fehlt im SHA-256-Cache"
    );

    let started_second = Instant::now();
    let second = LiveChatProvider::upload_file(gemini_live, filename, bytes, MIME_PDF)
        .await
        .unwrap_or_else(|err| {
            panic!("Gemini-Live-Chat-Cache-Upload ({label}) fehlgeschlagen: {err}")
        });
    let second_elapsed = started_second.elapsed();
    assert_eq!(
        second.id, first.id,
        "{label}: Zweiter Upload traf den SHA-256-Cache nicht"
    );
    assert_eq!(second.sha256, first.sha256, "{label}: SHA-256 stimmt nicht");
    println!(
        "[drive-live] Gemini-Cache ({label}): size={} B sha256={}… first={first_elapsed:.2?} cache_hit={second_elapsed:.2?} (id_match=true)",
        bytes.len(),
        &expected_sha[..12]
    );
    first.id
}

async fn verify_credentials_and_system_keyring(
    creds_path: &Path,
    temp_dir: &Path,
    original_raw: &str,
    original_token: &StoredDriveToken,
) {
    let copy_creds_path = temp_dir.join("conf/credentials.json");
    let copy_service = DriveService::new(
        build_drive_config(copy_creds_path.clone(), temp_dir.join("imports")),
        Arc::new(InMemorySecretStore::default()),
        Arc::new(NoopBrowserOpener),
    )
    .expect("Copy-DriveService erstellen");
    let installed = copy_service
        .install_credentials_file(creds_path)
        .expect("install_credentials_file");
    assert!(installed.credentials_configured);
    assert_mode_0600(&copy_creds_path, "installierte Test-credentials.json");
    assert_no_token_json_in(temp_dir);

    let sys_service = DriveService::new(
        build_drive_config(creds_path.to_path_buf(), temp_dir.join("sys-imports")),
        Arc::new(SystemSecretStore),
        Arc::new(NoopBrowserOpener),
    )
    .expect("System-DriveService erstellen");

    let status_before = sys_service.status().await;
    assert!(status_before.credentials_configured);
    assert!(status_before.connected);
    assert!(!status_before.token_expired);
    assert!(original_token.is_refreshable());

    let status_after_disconnect = sys_service.disconnect().await.expect("disconnect");
    assert!(!status_after_disconnect.connected);
    assert_eq!(
        SystemSecretStore
            .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
            .expect("Keyring nach disconnect lesen"),
        None
    );

    SystemSecretStore
        .set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, original_raw)
        .expect("Token wiederherstellen");
    assert!(sys_service.status().await.connected);
    println!("[drive-live] Keyring-Roundtrip (status -> disconnect -> restore): OK");
}

async fn verify_token_refresh_and_401_retry(
    creds_path: &Path,
    temp_dir: &Path,
    original_token: &StoredDriveToken,
    original_refresh: &str,
    restore_guard: &mut RestoreKeyringTokenGuard,
) -> (String, String) {
    let mem_refresh = Arc::new(InMemorySecretStore::default());
    let mut expired_token = original_token.clone();
    expired_token.access_token = "ya29.expired-for-live-refresh-test".to_string();
    expired_token.expires_at = Some(Timestamp::now() - SignedDuration::from_secs(3600));
    store_token_in_memory(&mem_refresh, &expired_token);

    let refresh_service = DriveService::new(
        build_drive_config(creds_path.to_path_buf(), temp_dir.join("refresh-imports")),
        Arc::clone(&mem_refresh),
        Arc::new(NoopBrowserOpener),
    )
    .expect("Refresh-DriveService erstellen");
    let started_refresh = Instant::now();
    let refresh_items = refresh_service
        .list_recent_files(None)
        .await
        .expect("Automatischer Token-Refresh muss erfolgreich sein");
    let (refreshed_raw, refreshed_token) = load_token_from_memory(&mem_refresh);
    assert_ne!(
        refreshed_token.access_token,
        "ya29.expired-for-live-refresh-test"
    );
    assert!(!refreshed_token.access_token.trim().is_empty());
    assert_eq!(
        refreshed_token.refresh_token.as_deref(),
        Some(original_refresh)
    );
    assert!(
        refreshed_token
            .expires_at
            .is_some_and(|exp| exp > Timestamp::now()),
        "Erneuertes expires_at muss in der Zukunft liegen"
    );
    restore_guard.replace(refreshed_raw);
    println!(
        "[drive-live] Token-Refresh (abgelaufenes access_token): OK items={} elapsed={:.2?}",
        refresh_items.len(),
        started_refresh.elapsed()
    );

    let mem_retry = Arc::new(InMemorySecretStore::default());
    let mut stale_token = refreshed_token.clone();
    stale_token.access_token = "ya29.invalid-token-live-401-retry".to_string();
    stale_token.expires_at = Some(Timestamp::now() + SignedDuration::from_secs(3600));
    store_token_in_memory(&mem_retry, &stale_token);

    let retry_service = DriveService::new(
        build_drive_config(creds_path.to_path_buf(), temp_dir.join("retry-imports")),
        Arc::clone(&mem_retry),
        Arc::new(NoopBrowserOpener),
    )
    .expect("Retry-DriveService erstellen");
    let started_retry = Instant::now();
    let retry_items = retry_service
        .list_recent_files(None)
        .await
        .expect("401-Refresh-Retry muss erfolgreich sein");
    let (retried_raw, retried_token) = load_token_from_memory(&mem_retry);
    assert_ne!(
        retried_token.access_token,
        "ya29.invalid-token-live-401-retry"
    );
    assert!(!retried_token.access_token.trim().is_empty());
    restore_guard.replace(retried_raw);
    println!(
        "[drive-live] 401-Refresh-Retry (ungültiges access_token): OK items={} elapsed={:.2?}",
        retry_items.len(),
        started_retry.elapsed()
    );

    (refreshed_token.access_token, retried_token.access_token)
}

async fn verify_live_invalid_grant(
    creds_path: &Path,
    temp_dir: &Path,
    original_token: &StoredDriveToken,
) {
    let mem_invalid = Arc::new(InMemorySecretStore::default());
    let invalid_token = StoredDriveToken {
        access_token: "ya29.expired-for-invalid-grant".to_string(),
        refresh_token: Some(DUMMY_INVALID_REFRESH_TOKEN.to_string()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_secs(3600)),
        scope: original_token.scope.clone(),
        token_type: original_token.token_type.clone(),
    };
    store_token_in_memory(&mem_invalid, &invalid_token);

    let invalid_service = DriveService::new(
        build_drive_config(creds_path.to_path_buf(), temp_dir.join("invalid-imports")),
        Arc::clone(&mem_invalid),
        Arc::new(NoopBrowserOpener),
    )
    .expect("Invalid-Grant-DriveService erstellen");
    let err = invalid_service
        .list_recent_files(None)
        .await
        .expect_err("invalid_grant muss fehlschlagen");
    match &err {
        CoreError::Provider { provider, message } => {
            assert_eq!(provider, "Google Drive");
            assert!(
                message.contains("Testing") && message.contains("7 Tagen"),
                "Erwarteter Testing-/7-Tage-Hinweis fehlt: {message}"
            );
            assert!(
                message.contains("neu an"),
                "Erwarteter Neuanmelde-Hinweis fehlt: {message}"
            );
        }
        other => panic!("Unerwarteter Fehlertyp bei invalid_grant: {other:?}"),
    }
    assert!(
        !invalid_service.status().await.connected,
        "Totes Token muss nach invalid_grant entfernt sein"
    );
    println!(
        "[drive-live] invalid_grant (live gegen Google): OK (Token entfernt, deutsche Meldung)"
    );
}

fn verify_app_logs_and_sqlite_clean(app_paths: &AppPaths, secrets: &[(&str, &str)]) {
    if let Ok(entries) = fs::read_dir(&app_paths.logs_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                let bytes = fs::read(&path).expect("App-Log lesen");
                assert_no_secrets_in_bytes(&bytes, secrets, "App-Logdatei");
            }
        }
    }
    if app_paths.db_file.exists() {
        let bytes = fs::read(&app_paths.db_file).expect("App-SQLite lesen");
        assert_no_secrets_in_bytes(&bytes, secrets, "App-SQLite");
    }
}

#[tokio::test]
#[ignore = "Live-Verifikation gegen Google OAuth2/Drive & GNOME Keyring (opt-in)"]
async fn live_drive_credentials_keyring_refresh_and_disconnect_roundtrip() {
    let log_buf = LogBuffer::default();
    let subscriber = build_masked_subscriber(log_buf.clone(), "debug");

    async {
        let (creds_path, is_custom_creds) = resolve_credentials_path();
        assert!(
            creds_path.exists(),
            "credentials.json nicht gefunden: {}",
            creds_path.display()
        );
        assert_mode_0600(&creds_path, "credentials.json");
        let creds = load_credentials_file(&creds_path, false).expect("credentials.json parsen");
        println!(
            "[drive-live] credentials.json gültig (mode=0600, has_project_id={})",
            creds.project_id.is_some()
        );

        let app_paths = AppPaths::resolve().expect("XDG-Pfade ermitteln");
        assert_no_token_json_in(&app_paths.config_dir);
        assert_no_token_json_in(&app_paths.data_dir);

        let (original_raw, original_token) = load_live_drive_token();
        assert!(
            original_token.is_refreshable(),
            "Gespeichertes Google-Drive-Token enthält kein refresh_token"
        );
        let original_refresh = original_token.refresh_token.clone().unwrap();
        let mut restore_guard = RestoreKeyringTokenGuard::new(original_raw.clone());

        let temp = tempfile::tempdir().expect("tempdir anlegen");
        verify_credentials_and_system_keyring(
            &creds_path,
            temp.path(),
            &original_raw,
            &original_token,
        )
        .await;
        let (refreshed_access, retried_access) = verify_token_refresh_and_401_retry(
            &creds_path,
            temp.path(),
            &original_token,
            &original_refresh,
            &mut restore_guard,
        )
        .await;
        verify_live_invalid_grant(&creds_path, temp.path(), &original_token).await;

        let secrets_to_check = [
            ("client_secret", creds.client_secret.as_str()),
            (
                "original_access_token",
                original_token.access_token.as_str(),
            ),
            ("refreshed_access_token", refreshed_access.as_str()),
            ("retried_access_token", retried_access.as_str()),
            ("refresh_token", original_refresh.as_str()),
            ("dummy_invalid_refresh", DUMMY_INVALID_REFRESH_TOKEN),
        ];
        assert_no_secrets_in_bytes(&log_buf.bytes(), &secrets_to_check, "Test-Logpuffer");
        if !is_custom_creds {
            verify_app_logs_and_sqlite_clean(&app_paths, &secrets_to_check);
        }
        println!("[drive-live] Secret-Leckcheck (Logpuffer, App-Logs, App-SQLite): 0 Treffer");
    }
    .with_subscriber(subscriber)
    .await;
}

async fn verify_list_and_search(
    service: &DriveService<SystemSecretStore, NoopBrowserOpener>,
) -> Vec<DriveFileItem> {
    let started_list = Instant::now();
    let items = service
        .list_recent_files(None)
        .await
        .expect("Drive-Dateiliste abrufen");
    let (pdfs, docs, slides, sheets, others) = count_drive_kinds(&items);
    println!(
        "[drive-live] list_recent_files: total={} (pdf={pdfs}, doc={docs}, slides={slides}, sheets={sheets}, other={others}) elapsed={:.2?}",
        items.len(),
        started_list.elapsed()
    );
    if let Some(term) = items.first().and_then(|item| safe_search_term(&item.name)) {
        let started_search = Instant::now();
        let filtered = service
            .list_recent_files(Some(&term))
            .await
            .expect("Drive-Suche abrufen");
        assert!(
            !filtered.is_empty(),
            "Drive-Suche nach existierendem Teilbegriff darf nicht leer sein"
        );
        println!(
            "[drive-live] list_recent_files(search): matches={} elapsed={:.2?}",
            filtered.len(),
            started_search.elapsed()
        );
    }
    items
}

async fn verify_pdf_download(
    service: &DriveService<SystemSecretStore, NoopBrowserOpener>,
    items: &[DriveFileItem],
) -> Option<(String, Vec<u8>)> {
    let pdf_ref = optional_env("AIBUI_DRIVE_LIVE_PDF_REF").or_else(|| {
        items
            .iter()
            .find(|item| {
                item.kind == DriveItemKind::Pdf && item.size.unwrap_or(0) <= MAX_AUTO_PDF_BYTES
            })
            .map(|item| item.id.clone())
    })?;
    let started = Instant::now();
    let res = service
        .import_file(&pdf_ref)
        .await
        .expect("PDF-Download aus Drive");
    assert!(
        !res.exported_as_pdf,
        "Echtes PDF darf nicht exportiert werden"
    );
    let bytes = assert_pdf_file(&res.local_path, res.size, "PDF-Download");
    println!(
        "[drive-live] PDF-Download: mime={} size={} B exported=false sha256={}… elapsed={:.2?}",
        res.mime_type,
        res.size,
        &sha256_hex(&bytes)[..12],
        started.elapsed()
    );
    Some((res.name, bytes))
}

async fn verify_binary_link_and_errors(
    service: &DriveService<SystemSecretStore, NoopBrowserOpener>,
    http: &reqwest::Client,
    access_token: &str,
) {
    let binary_ref = match optional_env("AIBUI_DRIVE_LIVE_BINARY_REF") {
        Some(custom) => Some((custom, "<env>".to_string())),
        None => discover_small_binary_file(http, access_token)
            .await
            .map(|(id, mime)| (format!("https://drive.google.com/file/d/{id}/view"), mime)),
    };
    if let Some((link, discovered_mime)) = binary_ref {
        let started = Instant::now();
        let batch = service
            .import_files(&[link])
            .await
            .expect("Binär-Link-Import");
        assert!(
            batch.errors.is_empty(),
            "Binär-Import meldete Fehler: {:?}",
            batch.errors
        );
        assert_eq!(batch.imported.len(), 1);
        let item = &batch.imported[0];
        assert!(!item.exported_as_pdf);
        let meta = fs::metadata(&item.local_path).expect("Importierte Binärdatei prüfen");
        assert!(meta.len() > 0 && meta.len() == item.size);
        let single = vec![item.name.clone()];
        let g_ok =
            validate_files_for_provider_with_options(Provider::Gemini, &single, false).is_empty();
        let o_ok =
            validate_files_for_provider_with_options(Provider::OpenAi, &single, false).is_empty();
        let c_plain_ok =
            validate_files_for_provider_with_options(Provider::Claude, &single, false).is_empty();
        let c_code_ok =
            validate_files_for_provider_with_options(Provider::Claude, &single, true).is_empty();
        println!(
            "[drive-live] Binär-Link-Import: ext={} mime={} (discovered={discovered_mime}) size={} B elapsed={:.2?} valid=(gemini:{g_ok}, openai:{o_ok}, claude:{c_plain_ok}, claude_code:{c_code_ok})",
            safe_extension(&item.name),
            item.mime_type,
            item.size,
            started.elapsed()
        );
    } else {
        println!("[drive-live] Binär-Link-Import: keine kleine Binärdatei gefunden (übersprungen)");
    }
}

async fn verify_drive_errors(service: &DriveService<SystemSecretStore, NoopBrowserOpener>) {
    let missing = service
        .import_files(&[NONEXISTENT_DRIVE_ID.to_string()])
        .await
        .expect("import_files liefert Teilfehler bei 404");
    assert!(missing.imported.is_empty());
    assert_eq!(missing.errors.len(), 1);
    assert!(
        missing.errors[0].contains("HTTP 404") && missing.errors[0].contains("nicht gefunden"),
        "Unerwartete 404-Meldung: {}",
        missing.errors[0]
    );
    println!("[drive-live] 404-Fehlermeldung (live gegen Drive): OK");

    if let Some(oversized_ref) = optional_env("AIBUI_DRIVE_LIVE_OVERSIZED_REF") {
        let err = service
            .import_file(&oversized_ref)
            .await
            .expect_err(">10-MB-Export muss fehlschlagen");
        assert!(
            err.to_string().contains("10-MB"),
            "Erwarteter 10-MB-Hinweis fehlt: {err}"
        );
        println!("[drive-live] 10-MB-Exportlimit (live): OK");
    } else {
        println!(
            "[drive-live] 10-MB-Exportlimit: übersprungen (AIBUI_DRIVE_LIVE_OVERSIZED_REF nicht gesetzt)"
        );
    }
}

async fn verify_provider_validation_and_gemini_cache(
    temp_dir: &Path,
    http: &reqwest::Client,
    gemini_key: &str,
    gemini_source: KeySource,
    downloaded_pdf: Option<&(String, Vec<u8>)>,
    first_export: &(String, String, Vec<u8>),
) -> PathBuf {
    let mut pdf_names = vec![first_export.0.clone()];
    if let Some((name, _)) = downloaded_pdf {
        pdf_names.push(name.clone());
    }
    for provider in [Provider::Gemini, Provider::OpenAi, Provider::Claude] {
        let errs = validate_files_for_provider_with_options(provider, &pdf_names, false);
        assert!(
            errs.is_empty(),
            "Endungsprüfung für {provider:?} schlug für PDFs fehl: {errs:?}"
        );
    }
    println!(
        "[drive-live] PDF-Endungsprüfung (Gemini, OpenAI, Claude): OK ({} Dateien)",
        pdf_names.len()
    );

    let db_path = temp_dir.join("cache-check.sqlite");
    let store = Arc::new(Mutex::new(
        JobStore::open(&db_path).expect("Temp-SQLite öffnen"),
    ));
    let cache = Arc::new(SharedJobStoreCache::new(store));
    let data_dir = temp_dir.join("gemini-data");
    let gemini_batch = GeminiProvider::new(gemini_key.to_string(), cache.clone(), &data_dir)
        .expect("GeminiProvider initialisieren");
    let gemini_live = GeminiLiveChatProvider::new(gemini_key.to_string(), cache.clone(), &data_dir)
        .expect("GeminiLiveChatProvider initialisieren");
    println!("[drive-live] Gemini-Key-Quelle: {gemini_source:?}");

    let mut uploaded_ids = Vec::new();
    if let Some((pdf_name, pdf_bytes)) = downloaded_pdf {
        uploaded_ids.push(
            check_gemini_upload_and_cache(
                &gemini_batch,
                &gemini_live,
                &cache,
                "PDF-Download",
                pdf_name,
                pdf_bytes,
            )
            .await,
        );
    }
    uploaded_ids.push(
        check_gemini_upload_and_cache(
            &gemini_batch,
            &gemini_live,
            &cache,
            "Workspace-PDF-Export",
            &first_export.0,
            &first_export.2,
        )
        .await,
    );
    for remote_id in &uploaded_ids {
        cleanup_gemini_file(http, gemini_key, remote_id).await;
    }
    db_path
}

#[tokio::test]
#[ignore = "Live-Verifikation: Drive-Import, PDF-/Workspace-Export, Validierung & Gemini-SHA-256-Cache (opt-in)"]
async fn live_drive_list_search_import_export_validation_and_gemini_cache() {
    let log_buf = LogBuffer::default();
    let subscriber = build_masked_subscriber(log_buf.clone(), "debug");

    async {
        let (creds_path, _) = resolve_credentials_path();
        let creds = load_credentials_file(&creds_path, false).expect("credentials.json parsen");
        let (_, initial_token) = load_live_drive_token();
        let (gemini_key, gemini_source) = load_live_gemini_key();

        let temp = tempfile::tempdir().expect("tempdir anlegen");
        let service = DriveService::new(
            build_drive_config(creds_path, temp.path().join("imports")),
            Arc::new(SystemSecretStore),
            Arc::new(NoopBrowserOpener),
        )
        .expect("DriveService erstellen");

        let items = verify_list_and_search(&service).await;
        let downloaded_pdf = verify_pdf_download(&service, &items).await;
        let doc_export = check_workspace_export(
            &service,
            "GoogleDocs",
            "AIBUI_DRIVE_LIVE_DOC_REF",
            &items,
            DriveItemKind::GoogleDoc,
        )
        .await;
        let slides_export = check_workspace_export(
            &service,
            "GoogleSlides",
            "AIBUI_DRIVE_LIVE_SLIDES_REF",
            &items,
            DriveItemKind::GoogleSlides,
        )
        .await;
        let sheets_export = check_workspace_export(
            &service,
            "GoogleSheets",
            "AIBUI_DRIVE_LIVE_SHEETS_REF",
            &items,
            DriveItemKind::GoogleSheets,
        )
        .await;
        let first_export = doc_export.or(slides_export).or(sheets_export).expect(
            "Mindestens ein Google-Workspace-Dokument (Doc/Slides/Sheets) für PDF-Export benötigt",
        );

        let http = build_http_client(&HttpClientConfig::default()).expect("HTTP-Client bauen");
        let (_, fresh_token) = load_live_drive_token();
        verify_binary_link_and_errors(&service, &http, &fresh_token.access_token).await;
        verify_drive_errors(&service).await;

        let db_path = verify_provider_validation_and_gemini_cache(
            temp.path(),
            &http,
            &gemini_key,
            gemini_source,
            downloaded_pdf.as_ref(),
            &first_export,
        )
        .await;

        let secrets_to_check = [
            ("client_secret", creds.client_secret.as_str()),
            ("initial_access_token", initial_token.access_token.as_str()),
            ("fresh_access_token", fresh_token.access_token.as_str()),
            (
                "refresh_token",
                initial_token.refresh_token.as_deref().unwrap_or(""),
            ),
            ("gemini_api_key", gemini_key.as_str()),
        ];
        assert_no_secrets_in_bytes(&log_buf.bytes(), &secrets_to_check, "Test-Logpuffer");
        let db_bytes = fs::read(&db_path).expect("Temp-SQLite lesen");
        assert_no_secrets_in_bytes(&db_bytes, &secrets_to_check, "Temp-SQLite");
        println!("[drive-live] Secret-Leckcheck (Logpuffer & Temp-SQLite): 0 Treffer");
    }
    .with_subscriber(subscriber)
    .await;
}

#[tokio::test]
#[ignore = "Interaktiver Browser-OAuth2-Connect gegen Google (nur mit AIBUI_DRIVE_LIVE_INTERACTIVE_CONNECT=1)"]
async fn live_drive_interactive_oauth_connect() {
    if optional_env("AIBUI_DRIVE_LIVE_INTERACTIVE_CONNECT").as_deref() != Some("1") {
        println!(
            "[drive-live] Interaktiver OAuth2-Connect übersprungen \
             (setze AIBUI_DRIVE_LIVE_INTERACTIVE_CONNECT=1 für Browser-Freigabe)."
        );
        return;
    }

    let (creds_path, _) = resolve_credentials_path();
    let temp = tempfile::tempdir().expect("tempdir anlegen");
    let service = DriveService::new(
        build_drive_config(creds_path, temp.path().join("imports")),
        Arc::new(SystemSecretStore),
        Arc::new(XdgBrowserOpener),
    )
    .expect("DriveService erstellen");
    let status = service
        .connect()
        .await
        .expect("Interaktiver OAuth2-Connect");
    assert!(status.connected);
    assert!(!status.token_expired);
    println!("[drive-live] Interaktiver OAuth2-Connect: OK");
}
