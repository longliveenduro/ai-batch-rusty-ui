//! Vollständig offline laufende End-to-End-Tests für die Google-Drive-Integration (M5, #9).
//!
//! Testet OAuth2 (Loopback + PKCE S256), Schlüsselbund-Speicherung, Token-Refresh,
//! `invalid_grant` (Testing-Status), Drive API v3 (Liste, Suche, PDF-Download,
//! Google-Docs/-Slides/-Sheets-Export, Binärdownload), SHA-256-Cache-Wiederverwendung,
//! Anbieter-Endungsprüfung und Secret-Maskierung gegen lokale Mock-HTTP-Server.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aibui_core::{
    BrowserOpener, CoreError, DRIVE_OAUTH_KEYRING_ACCOUNT, DRIVE_READONLY_SCOPE, DiscoveryRoot,
    DriveClientCredentials, DriveConfig, DriveCredentialsSource, DriveItemKind, DriveService,
    DriveSetupPage, FileUploadRequest, InMemorySecretStore, JobStore, MIME_GOOGLE_DOC,
    MIME_GOOGLE_SHEETS, MIME_GOOGLE_SLIDES, MIME_PDF, Provider, SecretStore, SharedJobStoreCache,
    StoredDriveToken, UploadReceipt, build_masked_subscriber, get_or_upload_file_simple,
    parse_query_params, s256_challenge, validate_files_for_provider_with_options,
};
use jiff::{SignedDuration, Timestamp};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone)]
struct MockResponse {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl MockResponse {
    fn json(status: u16, value: serde_json::Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            body: serde_json::to_vec(&value).unwrap(),
        }
    }

    fn bytes(status: u16, content_type: &'static str, body: &[u8]) -> Self {
        Self {
            status,
            content_type,
            body: body.to_vec(),
        }
    }
}

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    target: String,
    auth: Option<String>,
    body: String,
}

#[derive(Default)]
struct MockServerState {
    requests: Vec<CapturedRequest>,
    routes: VecDeque<(String, MockResponse)>,
}

struct MockHttpServer {
    base_url: String,
    state: Arc<Mutex<MockServerState>>,
    task: tokio::task::JoinHandle<()>,
}

impl MockHttpServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(Mutex::new(MockServerState::default()));
        let state_bg = Arc::clone(&state);

        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let req = read_http_request(&mut stream).await;
                let resp = {
                    let mut guard = state_bg.lock().unwrap();
                    guard.requests.push(req.clone());
                    let pos = guard
                        .routes
                        .iter()
                        .position(|(needle, _)| req.target.contains(needle));
                    pos.map(|idx| guard.routes.remove(idx).unwrap().1)
                        .unwrap_or_else(|| {
                            MockResponse::json(404, json!({ "error": { "message": "unmatched" } }))
                        })
                };
                write_http_response(&mut stream, &resp).await;
            }
        });

        Self {
            base_url: format!("http://{addr}"),
            state,
            task,
        }
    }

    fn push_route(&self, needle: &str, response: MockResponse) {
        self.state
            .lock()
            .unwrap()
            .routes
            .push_back((needle.to_string(), response));
    }

    fn requests(&self) -> Vec<CapturedRequest> {
        self.state.lock().unwrap().requests.clone()
    }
}

impl Drop for MockHttpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_http_request(stream: &mut TcpStream) -> CapturedRequest {
    let mut buf = vec![0u8; 65536];
    let mut total = 0usize;
    let header_end = loop {
        let n = stream.read(&mut buf[total..]).await.unwrap_or(0);
        if n == 0 {
            break total;
        }
        total += n;
        if let Some(pos) = buf[..total].windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("").to_string();
    let mut auth = None;
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "authorization" {
                auth = Some(val.to_string());
            } else if key == "content-length" {
                content_len = val.parse::<usize>().unwrap_or(0);
            }
        }
    }
    let mut body_bytes = buf[header_end..total].to_vec();
    while body_bytes.len() < content_len {
        let mut chunk = vec![0u8; content_len - body_bytes.len()];
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
    }
    CapturedRequest {
        method,
        target,
        auth,
        body: String::from_utf8_lossy(&body_bytes[..body_bytes.len().min(content_len)])
            .into_owned(),
    }
}

async fn write_http_response(stream: &mut TcpStream, resp: &MockResponse) {
    let header = format!(
        "HTTP/1.1 {} Test\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        resp.content_type,
        resp.body.len()
    );
    let _ = stream.write_all(header.as_bytes()).await;
    let _ = stream.write_all(&resp.body).await;
    let _ = stream.shutdown().await;
}

#[derive(Clone)]
enum BrowserAction {
    Success {
        send_favicon: bool,
        code: &'static str,
    },
    WrongState,
    Error {
        code: &'static str,
        desc: &'static str,
    },
    DoNothing,
}

struct FakeBrowser {
    urls: Mutex<Vec<String>>,
    action: BrowserAction,
}

impl FakeBrowser {
    fn new(action: BrowserAction) -> Self {
        Self {
            urls: Mutex::new(Vec::new()),
            action,
        }
    }

    fn opened_urls(&self) -> Vec<String> {
        self.urls.lock().unwrap().clone()
    }
}

fn send_loopback_get(redirect_uri: &str, path_and_query: &str) {
    let host_port = redirect_uri
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let mut stream = std::net::TcpStream::connect(host_port).expect("Loopback verbinden");
    let req =
        format!("GET {path_and_query} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).unwrap();
    let mut sink = Vec::new();
    let _ = std::io::Read::read_to_end(&mut stream, &mut sink);
}

impl BrowserOpener for FakeBrowser {
    fn open_url(&self, url: &str) -> Result<(), CoreError> {
        self.urls.lock().unwrap().push(url.to_string());
        let query = url.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params = parse_query_params(query);
        let Some(redirect_uri) = params.get("redirect_uri").cloned() else {
            return Ok(());
        };
        let state = params.get("state").expect("state").clone();
        let action = self.action.clone();

        // Wie `xdg-open` kehrt der Browser-Starter sofort zurück, bevor der Redirect eintrifft.
        std::thread::spawn(move || match action {
            BrowserAction::Success { send_favicon, code } => {
                if send_favicon {
                    send_loopback_get(&redirect_uri, "/favicon.ico");
                }
                send_loopback_get(&redirect_uri, &format!("/?code={code}&state={state}"));
            }
            BrowserAction::WrongState => {
                send_loopback_get(&redirect_uri, "/?code=abc123&state=falscher-state");
            }
            BrowserAction::Error { code, desc } => {
                send_loopback_get(
                    &redirect_uri,
                    &format!("/?error={code}&error_description={desc}"),
                );
            }
            BrowserAction::DoNothing => {}
        });
        Ok(())
    }
}

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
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

fn write_test_credentials(path: &Path, server_url: &str, client_secret: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let payload = json!({
        "installed": {
            "client_id": "test-client-id.apps.googleusercontent.com",
            "project_id": "test-proj",
            "auth_uri": format!("{server_url}/auth"),
            "token_uri": format!("{server_url}/token"),
            "client_secret": client_secret,
            "redirect_uris": ["http://localhost"]
        }
    });
    fs::write(path, serde_json::to_string_pretty(&payload).unwrap()).unwrap();
}

fn store_token(secrets: &InMemorySecretStore, token: &StoredDriveToken) {
    secrets
        .set_named_secret(
            DRIVE_OAUTH_KEYRING_ACCOUNT,
            &serde_json::to_string(token).unwrap(),
        )
        .unwrap();
}

#[tokio::test]
async fn connect_flow_uses_pkce_loopback_stores_token_in_keyring_and_leaks_no_secrets() {
    let server = MockHttpServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let creds_path = dir.path().join("conf/credentials.json");
    let imports_dir = dir.path().join("data/drive-imports");
    let client_secret = "GOCSPX-UltraSecretClient999";
    let auth_code = "4/0AY0e-g7SecretCodeForTest";
    let access_token = "ya29.a0ARrdaM_SecretAccessToken123456";
    let refresh_token = "1//0gSecretRefreshToken1234567890abcd";

    write_test_credentials(&creds_path, &server.base_url, client_secret);
    server.push_route(
        "/token",
        MockResponse::json(
            200,
            json!({
                "access_token": access_token,
                "refresh_token": refresh_token,
                "expires_in": 3600,
                "scope": DRIVE_READONLY_SCOPE,
                "token_type": "Bearer"
            }),
        ),
    );

    let secrets = Arc::new(InMemorySecretStore::default());
    let browser = Arc::new(FakeBrowser::new(BrowserAction::Success {
        send_favicon: true,
        code: auth_code,
    }));
    let config = DriveConfig::for_test(
        creds_path.clone(),
        imports_dir,
        format!("{}/drive/v3", server.base_url),
        Duration::from_secs(5),
    );
    let service = DriveService::new(config, Arc::clone(&secrets), Arc::clone(&browser)).unwrap();

    let log_buf = LogBuffer::default();
    let subscriber = build_masked_subscriber(log_buf.clone(), "debug");
    let _guard = tracing::subscriber::set_default(subscriber);

    let status = service.connect().await.unwrap();
    assert!(status.credentials_configured);
    assert!(status.connected);
    assert!(!status.token_expired);

    // Prüfe Authorization-URL (PKCE S256, drive.readonly, offline, consent)
    let opened = browser.opened_urls();
    assert_eq!(opened.len(), 1);
    let auth_params = parse_query_params(opened[0].split_once('?').unwrap().1);
    assert_eq!(
        auth_params.get("scope").map(String::as_str),
        Some(DRIVE_READONLY_SCOPE)
    );
    assert_eq!(
        auth_params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(
        auth_params.get("access_type").map(String::as_str),
        Some("offline")
    );
    assert_eq!(
        auth_params.get("prompt").map(String::as_str),
        Some("consent")
    );

    // Prüfe Token-Exchange-Request inkl. passender PKCE-Challenge
    let token_req = server.requests().into_iter().next().unwrap();
    assert_eq!(token_req.method, "POST");
    let form = parse_query_params(&token_req.body);
    assert_eq!(form.get("code").map(String::as_str), Some(auth_code));
    assert_eq!(
        form.get("grant_type").map(String::as_str),
        Some("authorization_code")
    );
    assert_eq!(
        form.get("client_secret").map(String::as_str),
        Some(client_secret)
    );
    let verifier = form.get("code_verifier").unwrap();
    assert_eq!(
        s256_challenge(verifier),
        *auth_params.get("code_challenge").unwrap()
    );

    // Token liegt ausschließlich im SecretStore, keine token.json auf Platte
    let stored_raw = secrets
        .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
        .unwrap()
        .expect("Token muss im SecretStore liegen");
    let stored: StoredDriveToken = serde_json::from_str(&stored_raw).unwrap();
    assert_eq!(stored.access_token, access_token);
    assert_eq!(stored.refresh_token.as_deref(), Some(refresh_token));
    assert!(!dir.path().join("conf/token.json").exists());
    assert!(!dir.path().join("data/token.json").exists());

    // Keine Geheimnisse in Logs
    let logs = log_buf.text();
    for secret in [
        client_secret,
        auth_code,
        access_token,
        refresh_token,
        verifier,
    ] {
        assert!(
            !logs.contains(secret),
            "Geheimnis im Log gefunden: {secret}"
        );
    }
}

#[tokio::test]
async fn callback_rejects_state_mismatch_access_denied_and_timeout() {
    let server = MockHttpServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let creds_path = dir.path().join("credentials.json");
    write_test_credentials(&creds_path, &server.base_url, "GOCSPX-Test1234567890");
    let secrets = Arc::new(InMemorySecretStore::default());

    let cfg = || {
        DriveConfig::for_test(
            creds_path.clone(),
            dir.path().join("imports"),
            format!("{}/drive/v3", server.base_url),
            Duration::from_millis(120),
        )
    };

    let wrong_state = DriveService::new(
        cfg(),
        Arc::clone(&secrets),
        Arc::new(FakeBrowser::new(BrowserAction::WrongState)),
    )
    .unwrap();
    assert!(
        wrong_state
            .connect()
            .await
            .unwrap_err()
            .to_string()
            .contains("OAuth-State")
    );

    let denied = DriveService::new(
        cfg(),
        Arc::clone(&secrets),
        Arc::new(FakeBrowser::new(BrowserAction::Error {
            code: "access_denied",
            desc: "testing+user+missing",
        })),
    )
    .unwrap();
    let denied_msg = denied.connect().await.unwrap_err().to_string();
    assert!(denied_msg.contains("Zugriff blockiert"));
    assert!(denied_msg.contains("Testnutzer"));

    let timeout = DriveService::new(
        cfg(),
        Arc::clone(&secrets),
        Arc::new(FakeBrowser::new(BrowserAction::DoNothing)),
    )
    .unwrap();
    assert!(
        timeout
            .connect()
            .await
            .unwrap_err()
            .to_string()
            .contains("nicht rechtzeitig")
    );
}

#[tokio::test]
async fn refresh_invalid_grant_network_error_corrupt_token_and_401_retry() {
    let server = MockHttpServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let creds_path = dir.path().join("credentials.json");
    write_test_credentials(&creds_path, &server.base_url, "GOCSPX-Test1234567890");
    let secrets = Arc::new(InMemorySecretStore::default());
    let browser = Arc::new(FakeBrowser::new(BrowserAction::DoNothing));
    let config = DriveConfig::for_test(
        creds_path,
        dir.path().join("imports"),
        format!("{}/drive/v3", server.base_url),
        Duration::from_secs(2),
    );
    let service = DriveService::new(config, Arc::clone(&secrets), Arc::clone(&browser)).unwrap();

    // 1. Beschädigtes Token im SecretStore wird still verworfen
    secrets
        .set_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT, "{kaputt")
        .unwrap();
    assert!(!service.status().await.connected);
    assert!(
        secrets
            .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
            .unwrap()
            .is_none()
    );

    // 2. Abgelaufenes Token mit Refresh-Token wird erneuert und alter Refresh-Token bleibt erhalten
    let expired = StoredDriveToken {
        access_token: "ya29.altes_token_1234567890123456".to_string(),
        refresh_token: Some("1//alter_refresh_1234567890123456".to_string()),
        expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        scope: None,
        token_type: Some("Bearer".to_string()),
    };
    store_token(&secrets, &expired);
    server.push_route(
        "/token",
        MockResponse::json(
            200,
            json!({ "access_token": "ya29.neues_token_1234567890123456", "expires_in": 3600 }),
        ),
    );
    server.push_route("/files?", MockResponse::json(200, json!({ "files": [] })));
    let items = service.list_recent_files(None).await.unwrap();
    assert!(items.is_empty());
    let refreshed: StoredDriveToken = serde_json::from_str(
        &secrets
            .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(refreshed.access_token, "ya29.neues_token_1234567890123456");
    assert_eq!(
        refreshed.refresh_token.as_deref(),
        Some("1//alter_refresh_1234567890123456")
    );

    // 3. HTTP 401 auf Drive API triggert genau einen Force-Refresh-Retry
    server.push_route(
        "/files?",
        MockResponse::json(
            401,
            json!({ "error": { "message": "Invalid Credentials" } }),
        ),
    );
    server.push_route(
        "/token",
        MockResponse::json(
            200,
            json!({ "access_token": "ya29.retry_token_1234567890123456", "expires_in": 3600 }),
        ),
    );
    server.push_route("/files?", MockResponse::json(200, json!({ "files": [] })));
    assert!(service.list_recent_files(None).await.unwrap().is_empty());

    // 4. 5xx-Fehler beim Refresh behält das gespeicherte Token
    store_token(&secrets, &expired);
    server.push_route(
        "/token",
        MockResponse::json(503, json!({ "error": "temporarily_unavailable" })),
    );
    assert!(service.list_recent_files(None).await.is_err());
    assert!(
        secrets
            .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
            .unwrap()
            .is_some()
    );

    // 5. invalid_grant (Testing-Status nach 7 Tagen) löscht totes Token, öffnet NICHT den Browser
    server.push_route(
        "/token",
        MockResponse::json(400, json!({ "error": "invalid_grant" })),
    );
    let err = service
        .list_recent_files(None)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("7 Tagen") && err.contains("Testing"));
    assert!(
        secrets
            .get_named_secret(DRIVE_OAUTH_KEYRING_ACCOUNT)
            .unwrap()
            .is_none()
    );
    assert!(browser.opened_urls().is_empty());
}

fn seed_batch_import_routes(server: &MockHttpServer) {
    server.push_route(
        "/files/id_pdf_12345?fields=",
        MockResponse::json(
            200,
            json!({ "id": "id_pdf_12345", "name": "Skript", "mimeType": MIME_PDF }),
        ),
    );
    server.push_route(
        "/files/id_pdf_12345?alt=media",
        MockResponse::bytes(200, "application/pdf", b"%PDF-drive-1"),
    );
    server.push_route(
        "/files/id_doc_12345?fields=",
        MockResponse::json(
            200,
            json!({ "id": "id_doc_12345", "name": "Protokoll", "mimeType": MIME_GOOGLE_DOC }),
        ),
    );
    server.push_route(
        "/files/id_doc_12345/export",
        MockResponse::bytes(200, "application/pdf", b"%PDF-exported-doc"),
    );
    server.push_route(
        "/files/id_fld_12345?fields=",
        MockResponse::json(200, json!({ "id": "id_fld_12345", "name": "MeinOrdner", "mimeType": "application/vnd.google-apps.folder" })),
    );
    server.push_route(
        "/files/id_docx_1234?fields=",
        MockResponse::json(200, json!({ "id": "id_docx_1234", "name": "Brief.docx", "mimeType": "application/vnd.openxmlformats-officedocument.wordprocessingml.document" })),
    );
    server.push_route(
        "/files/id_docx_1234?alt=media",
        MockResponse::bytes(200, "application/octet-stream", b"PK-docx"),
    );
    server.push_route(
        "/files/id_mp3_12345?fields=",
        MockResponse::json(
            200,
            json!({ "id": "id_mp3_12345", "name": "Audio.mp3", "mimeType": "audio/mpeg" }),
        ),
    );
    server.push_route(
        "/files/id_mp3_12345?alt=media",
        MockResponse::bytes(200, "audio/mpeg", b"ID3-audio"),
    );
}

async fn assert_sha256_cache_hit_without_db_tokens(dir: &Path, name: &str, local_path: &str) {
    let db_path = dir.join("data/test.sqlite");
    let store = Arc::new(Mutex::new(JobStore::open(&db_path).unwrap()));
    let cache = SharedJobStoreCache::new(Arc::clone(&store));
    let pdf_bytes = fs::read(local_path).unwrap();
    let now = Timestamp::now();
    let uploads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let upload_fn = || {
        let ctr = Arc::clone(&uploads);
        async move {
            ctr.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(UploadReceipt {
                remote_file_id: "files/gemini-drive-1".to_string(),
                expires_at: Some(now + SignedDuration::from_hours(48)),
            })
        }
    };
    let req = FileUploadRequest {
        provider: Provider::Gemini,
        original_name: name,
        mime_type: MIME_PDF,
        bytes: &pdf_bytes,
        min_remaining_ttl: SignedDuration::ZERO,
    };
    let first = get_or_upload_file_simple(&cache, req, now, upload_fn)
        .await
        .unwrap();
    let req2 = FileUploadRequest {
        provider: Provider::Gemini,
        original_name: "andere-kopie.pdf",
        mime_type: MIME_PDF,
        bytes: &pdf_bytes,
        min_remaining_ttl: SignedDuration::ZERO,
    };
    let second = get_or_upload_file_simple(&cache, req2, now, || async {
        panic!("Zweiter Aufruf muss SHA-256-Cache treffen")
    })
    .await
    .unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!(uploads.load(std::sync::atomic::Ordering::SeqCst), 1);

    let db_bytes = fs::read(&db_path).unwrap();
    let db_text = String::from_utf8_lossy(&db_bytes);
    assert!(!db_text.contains("ya29.frisch_"));
    assert!(!db_text.contains("1//frisch_refresh_"));
}

async fn assert_list_files_query(
    service: &DriveService<InMemorySecretStore, FakeBrowser>,
    server: &MockHttpServer,
) {
    server.push_route(
        "/files?",
        MockResponse::json(
            200,
            json!({
                "files": [
                    { "id": "id_pdf_12345", "name": "Handbuch.pdf", "mimeType": MIME_PDF, "size": "12" },
                    { "id": "id_doc_12345", "name": "Notizen", "mimeType": MIME_GOOGLE_DOC },
                    { "id": "id_sld_12345", "name": "Folien", "mimeType": MIME_GOOGLE_SLIDES },
                    { "id": "id_sht_12345", "name": "Tabelle", "mimeType": MIME_GOOGLE_SHEETS }
                ]
            }),
        ),
    );
    let listed = service.list_recent_files(Some("O'Neil")).await.unwrap();
    assert_eq!(listed.len(), 4);
    assert_eq!(listed[0].kind, DriveItemKind::Pdf);
    assert!(!listed[0].will_export_as_pdf);
    assert_eq!(listed[1].kind, DriveItemKind::GoogleDoc);
    assert!(listed[1].will_export_as_pdf);
    assert_eq!(listed[2].kind, DriveItemKind::GoogleSlides);
    assert_eq!(listed[3].kind, DriveItemKind::GoogleSheets);

    let list_req = server.requests().into_iter().next().unwrap();
    assert_eq!(
        list_req.auth.as_deref(),
        Some("Bearer ya29.frisch_12345678901234567890")
    );
    let list_params = parse_query_params(list_req.target.split_once('?').unwrap().1);
    assert_eq!(
        list_params.get("supportsAllDrives").map(String::as_str),
        Some("true")
    );
    assert_eq!(
        list_params
            .get("includeItemsFromAllDrives")
            .map(String::as_str),
        Some("true")
    );
    assert_eq!(
        list_params.get("corpora").map(String::as_str),
        Some("allDrives")
    );
    assert!(list_params.get("q").unwrap().contains(r"O\'Neil"));
}

#[tokio::test]
async fn lists_imports_exports_validates_against_provider_and_hits_sha256_cache() {
    let server = MockHttpServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let creds_path = dir.path().join("credentials.json");
    let imports_dir = dir.path().join("data/drive-imports");
    write_test_credentials(&creds_path, &server.base_url, "GOCSPX-Test1234567890");
    let secrets = Arc::new(InMemorySecretStore::default());
    store_token(
        &secrets,
        &StoredDriveToken {
            access_token: "ya29.frisch_12345678901234567890".to_string(),
            refresh_token: Some("1//frisch_refresh_12345678901234".to_string()),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            scope: Some(DRIVE_READONLY_SCOPE.to_string()),
            token_type: Some("Bearer".to_string()),
        },
    );
    let config = DriveConfig::for_test(
        creds_path,
        imports_dir,
        format!("{}/drive/v3", server.base_url),
        Duration::from_secs(2),
    );
    let service = DriveService::new(
        config,
        Arc::clone(&secrets),
        Arc::new(FakeBrowser::new(BrowserAction::DoNothing)),
    )
    .unwrap();

    assert_list_files_query(&service, &server).await;

    seed_batch_import_routes(&server);
    let batch = service
        .import_files(&[
            "id_pdf_12345".to_string(),
            "https://docs.google.com/document/d/id_doc_12345/edit".to_string(),
            "id_fld_12345".to_string(),
            "id_docx_1234".to_string(),
            "id_mp3_12345".to_string(),
            "kaputt".to_string(),
        ])
        .await
        .unwrap();

    assert_eq!(batch.imported.len(), 4);
    assert_eq!(batch.errors.len(), 2);
    assert_eq!(batch.imported[0].name, "Skript.pdf");
    assert!(!batch.imported[0].exported_as_pdf);
    assert_eq!(batch.imported[1].name, "Protokoll.pdf");
    assert!(batch.imported[1].exported_as_pdf);
    assert_eq!(batch.imported[2].name, "Brief.docx");
    assert_eq!(batch.imported[3].name, "Audio.mp3");

    let names: Vec<String> = batch.imported.iter().map(|f| f.name.clone()).collect();
    assert!(validate_files_for_provider_with_options(Provider::Gemini, &names, false).is_empty());
    assert_eq!(
        validate_files_for_provider_with_options(Provider::Claude, &names, false).len(),
        2
    );
    let claude_with_code = validate_files_for_provider_with_options(Provider::Claude, &names, true);
    assert_eq!(claude_with_code.len(), 1);
    assert!(claude_with_code[0].contains("Audio.mp3"));

    assert_sha256_cache_hit_without_db_tokens(
        dir.path(),
        &batch.imported[0].name,
        &batch.imported[0].local_path,
    )
    .await;
}

#[tokio::test]
async fn app_remains_usable_without_credentials_json_and_disconnect_works() {
    let dir = tempfile::tempdir().unwrap();
    let secrets = Arc::new(InMemorySecretStore::default());
    let config = DriveConfig::for_test(
        dir.path().join("conf/credentials.json"),
        dir.path().join("data/drive-imports"),
        "http://127.0.0.1:9/drive/v3".to_string(),
        Duration::from_secs(1),
    );
    let service = DriveService::new(
        config,
        Arc::clone(&secrets),
        Arc::new(FakeBrowser::new(BrowserAction::DoNothing)),
    )
    .unwrap();
    let st = service.status().await;
    assert!(!st.credentials_configured);
    assert!(!st.connected);
    assert!(
        service
            .connect()
            .await
            .unwrap_err()
            .to_string()
            .contains("credentials.json")
    );
    assert!(service.list_recent_files(None).await.is_err());

    let mut env = BTreeMap::new();
    env.insert(Provider::Gemini, "dummy".to_string());
    let _ = InMemorySecretStore::with_env_fallback(env);
    let after_disc = service.disconnect().await.unwrap();
    assert!(!after_disc.connected);
}

#[tokio::test]
async fn embedded_credentials_allow_zero_config_connect_and_file_override_with_token_reset() {
    let server = MockHttpServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let creds_path = dir.path().join("conf/credentials.json");
    let secrets = Arc::new(InMemorySecretStore::default());
    let browser = Arc::new(FakeBrowser::new(BrowserAction::Success {
        send_favicon: false,
        code: "4/0AY0e-embedded-code",
    }));
    let embedded = DriveClientCredentials {
        client_id: "embedded-id.apps.googleusercontent.com".to_string(),
        client_secret: "GOCSPX-EmbeddedSecret12345".to_string(),
        auth_uri: format!("{}/auth", server.base_url),
        token_uri: format!("{}/token", server.base_url),
        project_id: Some("embedded-proj".to_string()),
    };
    let config = DriveConfig::for_test(
        creds_path.clone(),
        dir.path().join("data/drive-imports"),
        format!("{}/drive/v3", server.base_url),
        Duration::from_secs(5),
    )
    .with_embedded_credentials(embedded);
    let service = DriveService::new(config, Arc::clone(&secrets), Arc::clone(&browser)).unwrap();

    // 1. Ohne credentials.json ist der eingebaute App-Client aktiv.
    let initial = service.status().await;
    assert!(initial.credentials_configured);
    assert_eq!(initial.credentials_source, DriveCredentialsSource::Embedded);
    assert!(initial.embedded_credentials_available);
    assert!(!initial.custom_credentials_present);
    assert!(initial.credentials_error.is_none());

    server.push_route(
        "/token",
        MockResponse::json(
            200,
            json!({
                "access_token": "ya29.embedded_access_token_123456",
                "refresh_token": "1//embedded_refresh_token_123456",
                "expires_in": 3600,
                "scope": DRIVE_READONLY_SCOPE,
                "token_type": "Bearer"
            }),
        ),
    );
    let connected = service.connect().await.unwrap();
    assert!(connected.connected);
    let opened_auth = browser.opened_urls();
    assert!(opened_auth[0].contains("client_id=embedded-id.apps.googleusercontent.com"));

    // 2. Eigene credentials.json übersteuert Embedded und löscht das fremde Token.
    let overridden = service
        .install_credentials_pair(
            "custom-id.apps.googleusercontent.com",
            "GOCSPX-CustomSecret987654",
            Some("custom-proj"),
        )
        .unwrap();
    assert!(overridden.credentials_configured);
    assert_eq!(overridden.credentials_source, DriveCredentialsSource::File);
    assert!(overridden.custom_credentials_present);
    assert!(!overridden.connected);

    // 3. Dieselbe Client-ID per JSON-Paste behält das aktuelle Token.
    store_token(
        &secrets,
        &StoredDriveToken {
            access_token: "ya29.custom_access_token_123456".to_string(),
            refresh_token: Some("1//custom_refresh_token_123456".to_string()),
            expires_at: Some(Timestamp::now() + SignedDuration::from_hours(1)),
            scope: Some(DRIVE_READONLY_SCOPE.to_string()),
            token_type: Some("Bearer".to_string()),
        },
    );
    let same_client_json = json!({
        "installed": {
            "client_id": "custom-id.apps.googleusercontent.com",
            "client_secret": "GOCSPX-CustomSecret987654"
        }
    })
    .to_string();
    let kept = service.install_credentials_json(&same_client_json).unwrap();
    assert!(kept.connected);

    // 4. Ungültige credentials.json verdeckt Embedded explizit mit Fehlermeldung.
    fs::write(&creds_path, "{kaputt").unwrap();
    let broken = service.status().await;
    assert!(!broken.credentials_configured);
    assert_eq!(broken.credentials_source, DriveCredentialsSource::None);
    assert!(broken.custom_credentials_present);
    assert!(broken.credentials_error.is_some());
    assert!(service.connect().await.is_err());

    // 5. Entfernen fällt sauber auf Embedded zurück und invalidiert das Token.
    let restored = service.remove_credentials().unwrap();
    assert!(restored.credentials_configured);
    assert_eq!(
        restored.credentials_source,
        DriveCredentialsSource::Embedded
    );
    assert!(!restored.custom_credentials_present);
    assert!(restored.credentials_error.is_none());
    assert!(!restored.connected);
}

#[test]
fn discovers_candidates_and_opens_only_allowlisted_setup_pages() {
    let dir = tempfile::tempdir().unwrap();
    let downloads = dir.path().join("Downloads");
    fs::create_dir_all(&downloads).unwrap();
    fs::write(
        downloads.join("client_secret_demo.json"),
        json!({
            "installed": {
                "client_id": "9999999999-test.apps.googleusercontent.com",
                "client_secret": "GOCSPX-DiscoverSecret1234",
                "project_id": "disc-proj"
            }
        })
        .to_string(),
    )
    .unwrap();

    let secrets = Arc::new(InMemorySecretStore::default());
    let browser = Arc::new(FakeBrowser::new(BrowserAction::DoNothing));
    let config = DriveConfig::for_test(
        dir.path().join("conf/credentials.json"),
        dir.path().join("data/drive-imports"),
        "http://127.0.0.1:9/drive/v3".to_string(),
        Duration::from_secs(1),
    )
    .with_discovery_roots(vec![DiscoveryRoot {
        dir: downloads,
        label: "Downloads".to_string(),
        exact_file: None,
    }]);
    let service = DriveService::new(config, secrets, Arc::clone(&browser)).unwrap();

    let found = service.discover_credentials();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].source_label, "Downloads");
    assert_eq!(found[0].project_id.as_deref(), Some("disc-proj"));

    service
        .open_setup_page(DriveSetupPage::EnableDriveApi)
        .unwrap();
    service
        .open_setup_page(DriveSetupPage::AuthPlatformClients)
        .unwrap();
    let urls = browser.opened_urls();
    assert_eq!(
        urls,
        vec![
            DriveSetupPage::EnableDriveApi.url().to_string(),
            DriveSetupPage::AuthPlatformClients.url().to_string(),
        ]
    );
}
