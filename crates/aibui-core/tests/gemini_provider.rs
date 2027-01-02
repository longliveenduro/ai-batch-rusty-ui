//! Offline-Tests für [`GeminiProvider`] (analog `ai-batch-ui/tests/fake_gemini.py`)
//! sowie ein lokaler TCP-HTTP-Server-Test gegen [`GeminiHttpTransport`].

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aibui_core::gemini::background::{build_interaction_request, settled_rows};
use aibui_core::gemini::batch::build_batch_jsonl;
use aibui_core::gemini::images::IMAGE_HASH_LENGTH;
use aibui_core::gemini::parser::{
    interaction_errors, parse_batch_line, parse_batch_results, parse_interaction,
};
use aibui_core::{
    ArtifactStore, AutoNameConfig, BatchJobHandle, BatchProvider, BatchStartRequest, CachedFile,
    CoreError, DEFAULT_NAME_MODEL, ExecutionMode, FileCacheStore, GeminiApiError,
    GeminiBatchJobInfo, GeminiConfig, GeminiFileInfo, GeminiHttpTransport, GeminiProvider,
    GeminiTransport, HttpClientConfig, JobEntry, JobRow, JobStatus, JobStore, NAME_INSTRUCTION,
    NAME_MAX_OUTPUT_TOKENS, PriceBook, Provider, RowFile, SharedJobStoreCache, TokenUsage,
    UploadedFile, estimate_run_cost, finish_notice, sha256_hex,
};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const PNG_BYTES: &[u8] = b"\x89PNG-diagramm-1";
const JPG_BYTES: &[u8] = b"\xff\xd8-diagramm-2";

fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

#[derive(Default)]
struct FakeState {
    uploads: Vec<(String, Vec<u8>, String)>,
    upload_state: Option<String>,
    upload_error: Option<GeminiApiError>,
    get_file_responses: VecDeque<Result<GeminiFileInfo, GeminiApiError>>,
    downloaded_bytes: Vec<u8>,
    created_batches: Vec<(String, String, String)>,
    batch_get_response: Option<Result<GeminiBatchJobInfo, GeminiApiError>>,
    cancelled_batches: Vec<String>,
    interaction_requests: Vec<Value>,
    interaction_create_errors: VecDeque<Option<GeminiApiError>>,
    interaction_get_responses: BTreeMap<String, VecDeque<Result<Value, GeminiApiError>>>,
    interaction_gets: Vec<String>,
    cancelled_interactions: Vec<String>,
    interaction_cancel_errors: BTreeMap<String, GeminiApiError>,
    name_calls: Vec<(String, Value)>,
    name_response: Option<Result<Value, GeminiApiError>>,
}

#[derive(Default)]
struct FakeGeminiTransport {
    state: Mutex<FakeState>,
}

impl FakeGeminiTransport {
    fn lock(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().expect("Fake-Lock")
    }
}

#[async_trait]
impl GeminiTransport for FakeGeminiTransport {
    async fn upload_file(
        &self,
        display_name: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<GeminiFileInfo, GeminiApiError> {
        let mut st = self.lock();
        if let Some(err) = st.upload_error.clone() {
            return Err(err);
        }
        st.uploads.push((
            display_name.to_string(),
            bytes.to_vec(),
            mime_type.to_string(),
        ));
        let idx = st.uploads.len();
        let name = format!("files/up{idx}");
        Ok(GeminiFileInfo {
            uri: Some(format!("https://example.test/v1beta/{name}")),
            name,
            mime_type: Some(mime_type.to_string()),
            state: st.upload_state.clone(),
            expiration_time: None,
        })
    }

    async fn get_file(&self, name: &str) -> Result<GeminiFileInfo, GeminiApiError> {
        let mut st = self.lock();
        if let Some(resp) = st.get_file_responses.pop_front() {
            return resp;
        }
        Ok(GeminiFileInfo {
            name: name.to_string(),
            uri: Some(format!("https://example.test/v1beta/{name}")),
            mime_type: Some("application/pdf".to_string()),
            state: Some("ACTIVE".to_string()),
            expiration_time: None,
        })
    }

    async fn download_file(&self, _name: &str) -> Result<Vec<u8>, GeminiApiError> {
        Ok(self.lock().downloaded_bytes.clone())
    }

    async fn create_batch(
        &self,
        model: &str,
        input_file_name: &str,
        display_name: &str,
    ) -> Result<GeminiBatchJobInfo, GeminiApiError> {
        let mut st = self.lock();
        st.created_batches.push((
            model.to_string(),
            input_file_name.to_string(),
            display_name.to_string(),
        ));
        Ok(GeminiBatchJobInfo {
            name: format!("batches/fake{:06}", st.created_batches.len()),
            state: "JOB_STATE_PENDING".to_string(),
            model: Some(format!("models/{model}")),
            responses_file: None,
            error: None,
        })
    }

    async fn get_batch(&self, name: &str) -> Result<GeminiBatchJobInfo, GeminiApiError> {
        let st = self.lock();
        st.batch_get_response.clone().unwrap_or_else(|| {
            Ok(GeminiBatchJobInfo {
                name: name.to_string(),
                state: "JOB_STATE_RUNNING".to_string(),
                model: Some("models/gemini-4-carbon".to_string()),
                responses_file: None,
                error: None,
            })
        })
    }

    async fn cancel_batch(&self, name: &str) -> Result<(), GeminiApiError> {
        self.lock().cancelled_batches.push(name.to_string());
        Ok(())
    }

    async fn create_interaction(&self, request: Value) -> Result<Value, GeminiApiError> {
        let mut st = self.lock();
        if let Some(Some(err)) = st.interaction_create_errors.pop_front() {
            return Err(err);
        }
        st.interaction_requests.push(request);
        let id = format!("v1_fake{:06}", st.interaction_requests.len());
        Ok(json!({ "id": id, "status": "in_progress" }))
    }

    async fn get_interaction(&self, id: &str) -> Result<Value, GeminiApiError> {
        let mut st = self.lock();
        st.interaction_gets.push(id.to_string());
        if let Some(queue) = st.interaction_get_responses.get_mut(id)
            && let Some(resp) = queue.pop_front()
        {
            return resp;
        }
        Ok(json!({
            "id": id,
            "status": "completed",
            "model": "gemini-4-carbon",
            "steps": [{ "type": "model_output", "content": [{ "type": "text", "text": "Fertig" }] }],
            "usage": {
                "total_input_tokens": 100,
                "total_cached_tokens": 0,
                "total_output_tokens": 10,
                "total_thought_tokens": 5
            }
        }))
    }

    async fn cancel_interaction(&self, id: &str) -> Result<(), GeminiApiError> {
        let mut st = self.lock();
        if let Some(err) = st.interaction_cancel_errors.get(id).cloned() {
            return Err(err);
        }
        st.cancelled_interactions.push(id.to_string());
        Ok(())
    }

    async fn generate_content_quick(
        &self,
        model: &str,
        request: Value,
    ) -> Result<Value, GeminiApiError> {
        let mut st = self.lock();
        st.name_calls.push((model.to_string(), request));
        st.name_response.clone().unwrap_or_else(|| {
            Ok(json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            { "thought": true, "text": "Interne Überlegung" },
                            { "text": "„Kapitel 3 erklärt“." }
                        ]
                    },
                    "finishReason": "STOP"
                }]
            }))
        })
    }
}

fn fast_config() -> GeminiConfig {
    GeminiConfig {
        base_url: "https://example.test".to_string(),
        http: HttpClientConfig::default(),
        quick_http: HttpClientConfig::quick(),
        file_poll_interval: Duration::ZERO,
        file_processing_timeout: Duration::from_secs(5),
        retry_base_delay: Duration::ZERO,
    }
}

fn setup_provider(
    transport: Arc<FakeGeminiTransport>,
    config: GeminiConfig,
) -> (GeminiProvider, Arc<SharedJobStoreCache>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Mutex::new(JobStore::open_in_memory().unwrap()));
    let cache = Arc::new(SharedJobStoreCache::new(store));
    let provider = GeminiProvider::with_transport(transport, config, cache.clone(), dir.path());
    (provider, cache, dir)
}

fn uploaded(id: &str, name: &str, mime: &str) -> UploadedFile {
    UploadedFile {
        id: id.to_string(),
        original_name: name.to_string(),
        mime_type: mime.to_string(),
        sha256: sha256_hex(name.as_bytes()),
    }
}

fn sample_request(mode: ExecutionMode) -> BatchStartRequest {
    BatchStartRequest {
        label: "Mein Lauf".to_string(),
        model: "gemini-4-carbon".to_string(),
        mode,
        system: "Sei präzise.".to_string(),
        files: vec![
            uploaded(
                "https://example.test/v1beta/files/a",
                "bild.png",
                "image/png",
            ),
            uploaded(
                "https://example.test/v1beta/files/b",
                "bericht.pdf",
                "application/pdf",
            ),
        ],
        prompts: vec!["Götzen-Dämmerung".to_string(), "Zweiter Prompt".to_string()],
        thinking_effort: Some("high".to_string()),
        max_output_tokens: 32_768,
        enable_prompt_cache: false,
        enable_code_execution: false,
    }
}

fn file_info(name: &str, state: &str) -> GeminiFileInfo {
    GeminiFileInfo {
        name: name.to_string(),
        uri: Some(format!("https://example.test/v1beta/{name}")),
        mime_type: Some("application/pdf".to_string()),
        state: Some(state.to_string()),
        expiration_time: None,
    }
}

// ---------- Files API ----------

#[tokio::test]
async fn files_api_caches_by_sha256_and_uses_canonical_mime() {
    let fake = Arc::new(FakeGeminiTransport::default());
    let (provider, _cache, _dir) = setup_provider(fake.clone(), fast_config());

    let first = provider
        .upload_file("notizen.MD", b"Hallo Welt", "application/octet-stream")
        .await
        .unwrap();
    assert_eq!(first.mime_type, "text/plain");

    // Zweiter Upload mit gleichem Inhalt -> Cache-Treffer, kein weiterer Remote-Upload
    let second = provider
        .upload_file("kopie.md", b"Hallo Welt", "text/markdown")
        .await
        .unwrap();
    assert_eq!(second.id, first.id);
    assert_eq!(second.original_name, "kopie.md");
    assert_eq!(fake.lock().uploads.len(), 1);
    assert_eq!(fake.lock().uploads[0].2, "text/plain");
}

#[tokio::test]
async fn files_api_reuploads_on_expired_ttl_remote_404_or_non_active() {
    let fake = Arc::new(FakeGeminiTransport::default());
    let (provider, cache, _dir) = setup_provider(fake.clone(), fast_config());

    // 1. Abgelaufener Cache-Eintrag
    let bytes = b"PDF-Inhalt";
    let hash = sha256_hex(bytes);
    cache
        .put_cached_file(&CachedFile {
            provider: Provider::Gemini,
            sha256: hash.clone(),
            remote_file_id: "files/old".to_string(),
            mime_type: "application/pdf".to_string(),
            original_name: "alt.pdf".to_string(),
            created_at: Timestamp::now() - SignedDuration::from_hours(72),
            expires_at: Some(Timestamp::now() - SignedDuration::from_hours(1)),
        })
        .unwrap();
    provider.upload_file("alt.pdf", bytes, "").await.unwrap();
    assert_eq!(fake.lock().uploads.len(), 1);

    // 2. Remote 404
    fake.lock()
        .get_file_responses
        .push_back(Err(GeminiApiError::http_status(404, "Not found")));
    provider.upload_file("alt.pdf", bytes, "").await.unwrap();
    assert_eq!(fake.lock().uploads.len(), 2);

    // 3. Remote steht wieder auf PROCESSING
    fake.lock()
        .get_file_responses
        .push_back(Ok(file_info("files/up2", "PROCESSING")));
    provider.upload_file("alt.pdf", bytes, "").await.unwrap();
    assert_eq!(fake.lock().uploads.len(), 3);
}

#[tokio::test]
async fn files_api_polls_until_active_and_handles_failure_and_timeout() {
    // PROCESSING -> PROCESSING -> ACTIVE
    let fake = Arc::new(FakeGeminiTransport::default());
    fake.lock().upload_state = Some("PROCESSING".to_string());
    fake.lock()
        .get_file_responses
        .push_back(Ok(file_info("files/up1", "PROCESSING")));
    fake.lock()
        .get_file_responses
        .push_back(Ok(file_info("files/up1", "ACTIVE")));
    let (provider, _cache, _dir) = setup_provider(fake.clone(), fast_config());
    let ok = provider.upload_file("dok.pdf", b"A", "").await.unwrap();
    assert_eq!(ok.id, "https://example.test/v1beta/files/up1");

    // FAILED -> Fehler und nichts im Cache gespeichert
    let fake_fail = Arc::new(FakeGeminiTransport::default());
    fake_fail.lock().upload_state = Some("FAILED".to_string());
    let (provider_fail, cache_fail, _dir2) = setup_provider(fake_fail, fast_config());
    let err = provider_fail
        .upload_file("kaputt.pdf", b"B", "")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("FAILED"));
    assert!(
        cache_fail
            .get_cached_file(Provider::Gemini, &sha256_hex(b"B"))
            .unwrap()
            .is_none()
    );

    // Timeout bei dauerhaftem PROCESSING
    let fake_timeout = Arc::new(FakeGeminiTransport::default());
    fake_timeout.lock().upload_state = Some("PROCESSING".to_string());
    fake_timeout
        .lock()
        .get_file_responses
        .push_back(Ok(file_info("files/up1", "PROCESSING")));
    let mut cfg = fast_config();
    cfg.file_processing_timeout = Duration::ZERO;
    let (provider_timeout, _cache3, _dir3) = setup_provider(fake_timeout, cfg);
    let err = provider_timeout
        .upload_file("langsam.pdf", b"C", "")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("PROCESSING"));
}

#[tokio::test]
async fn files_api_rejects_unknown_and_missing_extensions_before_upload() {
    let fake = Arc::new(FakeGeminiTransport::default());
    let (provider, _cache, _dir) = setup_provider(fake.clone(), fast_config());

    let zip_err = provider
        .upload_file("archiv.zip", b"Z", "")
        .await
        .unwrap_err();
    assert!(zip_err.to_string().contains(".zip"));
    let no_ext_err = provider
        .upload_file("LIESMICH", b"R", "")
        .await
        .unwrap_err();
    assert!(no_ext_err.to_string().contains("Ohne Endung"));
    assert!(fake.lock().uploads.is_empty());
}

// ---------- Batch API ----------

#[tokio::test]
async fn batch_start_preserves_prefix_order_umlauts_code_tool_and_standard_thinking() {
    let mut req = sample_request(ExecutionMode::Batch);
    req.enable_code_execution = true;
    let (jsonl, keyed) = build_batch_jsonl(&req, "https://example.test").unwrap();
    assert!(jsonl.contains("Götzen-Dämmerung"));
    assert_eq!(keyed.len(), 2);

    let first_line: Value = serde_json::from_str(jsonl.lines().next().unwrap()).unwrap();
    assert_eq!(first_line["key"], "prompt-1");
    let parts = first_line["request"]["contents"][0]["parts"]
        .as_array()
        .unwrap();
    assert_eq!(parts[0]["file_data"]["mime_type"], "image/png");
    assert_eq!(parts[1]["file_data"]["mime_type"], "application/pdf");
    assert_eq!(parts[2]["text"], "Götzen-Dämmerung");
    assert_eq!(
        first_line["request"]["system_instruction"]["parts"][0]["text"],
        "Sei präzise."
    );
    assert_eq!(
        first_line["request"]["generation_config"]["thinking_config"]["thinking_level"],
        "high"
    );
    assert_eq!(
        first_line["request"]["tools"],
        json!([{ "code_execution": {} }])
    );

    // Standard-Denktiefe und leere Systemanweisung werden weggelassen
    req.system.clear();
    req.thinking_effort = Some("Standard".to_string());
    req.enable_code_execution = false;
    req.enable_prompt_cache = false;
    let (jsonl_plain, _) = build_batch_jsonl(&req, "https://example.test").unwrap();
    let plain: Value = serde_json::from_str(jsonl_plain.lines().next().unwrap()).unwrap();
    assert!(plain["request"].get("system_instruction").is_none());
    assert!(
        plain["request"]["generation_config"]
            .get("thinking_config")
            .is_none()
    );
    assert!(plain["request"].get("tools").is_none());
    assert!(plain["request"].get("cache_control").is_none());

    // Start via BatchProvider lädt JSONL aus dem Speicher hoch und erzeugt Batch-Handle
    let fake = Arc::new(FakeGeminiTransport::default());
    let (provider, _cache, _dir) = setup_provider(fake.clone(), fast_config());
    let handle = provider
        .start_batch(sample_request(ExecutionMode::Batch))
        .await
        .unwrap();
    assert_eq!(handle.job_name, "batches/fake000001");
    assert!(!handle.is_background());
    assert_eq!(fake.lock().uploads[0].2, "jsonl");
    assert_eq!(
        fake.lock().created_batches[0],
        (
            "gemini-4-carbon".to_string(),
            "files/up1".to_string(),
            "Mein Lauf".to_string()
        )
    );
}

fn sample_batch_jsonl_fixture(png_b64: &str, jpg_b64: &str) -> Vec<u8> {
    let line_10 = json!({
        "key": "prompt-10",
        "response": {
            "candidates": [{
                "content": { "parts": [{ "text": "Halbe Antwort" }] },
                "finish_reason": "MAX_TOKENS"
            }],
            "usage_metadata": {
                "prompt_token_count": 200,
                "cached_content_token_count": 50,
                "thoughts_token_count": 300,
                "candidates_token_count": 100,
                "tool_use_prompt_token_count": 1660
            },
            "model_version": "gemini-4-carbon"
        }
    });
    let line_1 = json!({
        "key": "prompt-1",
        "response": {
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "Denken", "thought": true },
                        { "text": "Ich zeichne." },
                        { "executableCode": { "language": "PYTHON", "code": "plt.plot([1,2])" } },
                        { "codeExecutionResult": { "outcome": "OUTCOME_OK" } },
                        { "inlineData": { "mimeType": "image/png", "data": png_b64 } },
                        { "inline_data": { "mime_type": "image/jpeg", "data": jpg_b64 } },
                        { "inlineData": { "mimeType": "image/png", "data": png_b64 } },
                        { "text": "Fertig." }
                    ]
                },
                "finishReason": "STOP"
            }],
            "usageMetadata": {
                "promptTokenCount": 1000,
                "cachedContentTokenCount": 400,
                "thoughtsTokenCount": 20,
                "candidatesTokenCount": 50,
                "toolUsePromptTokenCount": 2908
            },
            "modelVersion": "gemini-4-carbon"
        }
    });
    let line_2 = json!({
        "key": "prompt-2",
        "response": {
            "candidates": [{
                "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": png_b64 } }] },
                "finishReason": "STOP"
            }],
            "usageMetadata": { "promptTokenCount": 10 },
            "modelVersion": "gemini-4-carbon"
        }
    });
    format!("{line_10}\n\n{line_2}\n{line_1}\n").into_bytes()
}

#[tokio::test]
async fn batch_poll_parses_results_images_tool_tokens_and_cancel() {
    let png_b64 = b64(PNG_BYTES);
    let jpg_b64 = b64(JPG_BYTES);
    let fake = Arc::new(FakeGeminiTransport::default());
    fake.lock().downloaded_bytes = sample_batch_jsonl_fixture(&png_b64, &jpg_b64);
    fake.lock().batch_get_response = Some(Ok(GeminiBatchJobInfo {
        name: "batches/abc123".to_string(),
        state: "BATCH_STATE_SUCCEEDED".to_string(),
        model: Some("models/gemini-4-carbon".to_string()),
        responses_file: Some("files/out1".to_string()),
        error: None,
    }));

    let (provider, _cache, dir) = setup_provider(fake.clone(), fast_config());
    let mut prompts = BTreeMap::new();
    prompts.insert("prompt-1".to_string(), "Zeichne".to_string());
    prompts.insert("prompt-2".to_string(), "Nur Bild".to_string());
    prompts.insert("prompt-10".to_string(), "Lang".to_string());
    let handle = BatchJobHandle::batch("batches/abc123", prompts);

    let poll = provider.poll_batch(&handle).await.unwrap();
    assert_eq!(poll.status, JobStatus::Succeeded);
    assert_eq!(poll.provider_state, "JOB_STATE_SUCCEEDED");
    let rows = poll.rows.unwrap();
    assert_eq!(
        rows.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
        vec!["prompt-1", "prompt-2", "prompt-10"]
    );

    // Zeile 1: Bilder dedupliziert, Base64 nicht im JSON, Text mit Leerzeile getrennt
    assert_eq!(rows[0].text, "Ich zeichne.\n\nFertig.");
    assert_eq!(rows[0].files.len(), 2);
    assert_eq!(rows[0].files[0].name.as_deref(), Some("bild-1.png"));
    assert_eq!(rows[0].files[1].name.as_deref(), Some("bild-2.jpg"));
    assert_eq!(rows[0].files[0].id.len(), IMAGE_HASH_LENGTH);
    assert!(!serde_json::to_string(&rows[0]).unwrap().contains(&png_b64));
    assert_eq!(
        fs::read(dir.path().join(rows[0].files[0].path.as_deref().unwrap())).unwrap(),
        PNG_BYTES
    );
    assert_eq!(rows[0].usage.tool, 2908);
    assert_eq!(rows[0].usage.cached, 400);

    // Zeile 2: Bild ohne Text ist KEIN Fehler
    assert_eq!(rows[1].text, "");
    assert!(rows[1].error.is_none());
    assert_eq!(rows[1].files.len(), 1);

    // Zeile 10: snake_case + MAX_TOKENS mit Teiltext (kein Zeilenfehler, aber finish_notice)
    assert_eq!(rows[2].finish, "MAX_TOKENS");
    assert!(rows[2].error.is_none());
    assert_eq!(rows[2].usage.tool, 1660);
    let notice = finish_notice(&rows[2].finish, Provider::Gemini, ExecutionMode::Batch).unwrap();
    assert!(notice.hint.unwrap().contains("Hintergrund"));

    // Kosten-Integration: Batch (50 %) vs. Hintergrund (100 %) inkl. Tool-Use-Token
    let prices = PriceBook::built_in();
    let entry_batch = JobEntry {
        name: "batches/abc123".to_string(),
        provider: Provider::Gemini,
        mode: ExecutionMode::Batch,
        label: "Test".to_string(),
        model: "gemini-4-carbon".to_string(),
        files: Vec::new(),
        file_paths: Vec::new(),
        prompts: BTreeMap::new(),
        system: String::new(),
        think: "high".to_string(),
        max_out: 32_768,
        cache: None,
        code: Some(true),
        interactions: None,
        description: None,
        created: "2026-12-19T12:00:00".to_string(),
        status: JobStatus::Succeeded,
        provider_state: Some("JOB_STATE_SUCCEEDED".to_string()),
        api_model: Some("gemini-4-carbon".to_string()),
        container_id: None,
        error: None,
        rows: rows.clone(),
    };
    let mut entry_bg = entry_batch.clone();
    entry_bg.mode = ExecutionMode::Background;
    let cost_batch = estimate_run_cost(&prices, &entry_batch).unwrap();
    let cost_bg = estimate_run_cost(&prices, &entry_bg).unwrap();
    assert!(cost_batch.total_usd < cost_bg.total_usd);
    assert_eq!(
        cost_batch.total_usd * rust_decimal_macros::dec!(2),
        cost_bg.total_usd
    );

    // Cancel
    provider.cancel_batch(&handle).await.unwrap();
    assert_eq!(fake.lock().cancelled_batches, vec!["batches/abc123"]);
}

#[test]
fn batch_parser_handles_invalid_base64_disk_error_and_explicit_errors() {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = ArtifactStore::new(dir.path());
    let prompts = BTreeMap::new();

    // Ungültiges Base64
    let bad = json!({
        "key": "prompt-1",
        "response": {
            "candidates": [{
                "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": "!!nicht-base64!!" } }] },
                "finishReason": "STOP"
            }]
        }
    });
    let row = parse_batch_line(&bad, &prompts, Some((&artifacts, "batches/e1")));
    assert!(row.error.is_none());
    assert!(row.files[0].error.as_deref().unwrap().contains("Base64"));

    // Plattenfehler: artifacts als Datei anlegen
    let dir_err = tempfile::tempdir().unwrap();
    fs::write(dir_err.path().join("artifacts"), b"blockiert").unwrap();
    let blocked_artifacts = ArtifactStore::new(dir_err.path());
    let img_only = json!({
        "key": "prompt-1",
        "response": {
            "candidates": [{
                "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": b64(PNG_BYTES) } }] },
                "finishReason": "STOP"
            }]
        }
    });
    let row_disk = parse_batch_line(
        &img_only,
        &prompts,
        Some((&blocked_artifacts, "batches/e2")),
    );
    assert!(row_disk.error.is_none());
    assert!(row_disk.files[0].error.is_some());

    // Expliziter Fehler bleibt auch mit Bild erhalten
    let with_err = json!({
        "key": "prompt-1",
        "error": { "message": "Quota" },
        "response": {
            "candidates": [{
                "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": b64(PNG_BYTES) } }] },
                "finishReason": "STOP"
            }]
        }
    });
    let row_err = parse_batch_line(&with_err, &prompts, Some((&artifacts, "batches/e3")));
    assert_eq!(row_err.error, Some(json!({ "message": "Quota" })));
    assert_eq!(row_err.files.len(), 1);

    // Ohne Text und ohne Bild -> finishReason-Fehler
    let empty = json!({
        "key": "prompt-1",
        "response": { "candidates": [{ "content": { "parts": [] }, "finishReason": "SAFETY" }] }
    });
    let row_empty = parse_batch_line(&empty, &prompts, Some((&artifacts, "batches/e4")));
    assert_eq!(
        row_empty.error,
        Some(Value::String(
            "Keine Antwort (finishReason: SAFETY)".to_string()
        ))
    );

    // Re-Read überschreibt bestehendes Artefakt nicht
    let first = parse_batch_line(&img_only, &prompts, Some((&artifacts, "batches/e5")));
    let path = dir.path().join(first.files[0].path.as_deref().unwrap());
    fs::write(&path, b"manuell").unwrap();
    let again = parse_batch_line(&img_only, &prompts, Some((&artifacts, "batches/e5")));
    assert_eq!(again.files[0].path, first.files[0].path);
    assert_eq!(fs::read(&path).unwrap(), b"manuell");

    // Ungültige JSONL liefert CoreError
    assert!(parse_batch_results(b"{kaputt", &prompts, None).is_err());
}

// ---------- Hintergrund-Modus (Interactions API) ----------

#[tokio::test]
async fn background_start_maps_media_types_long_decode_and_retries_only_429() {
    let mut req = sample_request(ExecutionMode::Background);
    req.max_output_tokens = 1_048_576;
    req.enable_code_execution = true;
    req.files = vec![
        uploaded("files/doc1", "a.pdf", "application/pdf"),
        uploaded("files/img1", "b.png", "image/png"),
        uploaded("files/aud1", "c.mp3", "audio/mp3"),
        uploaded("files/vid1", "d.mp4", "video/mp4"),
    ];
    let body = build_interaction_request(&req, "Analysiere", "https://example.test");
    let types: Vec<&str> = body["input"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["type"].as_str().unwrap())
        .collect();
    assert_eq!(types, vec!["document", "image", "audio", "video", "text"]);
    assert_eq!(body["generation_config"]["max_output_tokens"], 1_048_576);
    assert_eq!(body["background"], true);
    assert_eq!(body["store"], true);
    assert_eq!(body["tools"], json!([{ "type": "code_execution" }]));
    assert_eq!(body["cache_control"], json!({ "mode": "off" }));

    let mut cached_req = req.clone();
    cached_req.enable_prompt_cache = true;
    let cached_body = build_interaction_request(&cached_req, "Analysiere", "https://example.test");
    assert!(cached_body.get("cache_control").is_none());

    let mut legacy_req = req.clone();
    legacy_req.model = "gemini-3.8-flash".to_string();
    legacy_req.enable_prompt_cache = false;
    let legacy_body = build_interaction_request(&legacy_req, "Analysiere", "https://example.test");
    assert!(legacy_body.get("cache_control").is_none());

    // 2× 429 werden wiederholt, der 3. Versuch gelingt
    let fake_429 = Arc::new(FakeGeminiTransport::default());
    fake_429
        .lock()
        .interaction_create_errors
        .push_back(Some(GeminiApiError::http_status(429, "Rate limit")));
    fake_429
        .lock()
        .interaction_create_errors
        .push_back(Some(GeminiApiError::http_status(429, "Rate limit")));
    let (provider_429, _c1, _d1) = setup_provider(fake_429.clone(), fast_config());
    let mut single = req.clone();
    single.prompts = vec!["Nur einer".to_string()];
    let handle = provider_429.start_batch(single.clone()).await.unwrap();
    assert!(handle.job_name.starts_with("bg-"));
    assert!(handle.is_background());
    assert_eq!(fake_429.lock().interaction_requests.len(), 1);

    // 3× 429 gibt nach 3 Versuchen auf
    let fake_giveup = Arc::new(FakeGeminiTransport::default());
    for _ in 0..3 {
        fake_giveup
            .lock()
            .interaction_create_errors
            .push_back(Some(GeminiApiError::http_status(429, "Rate limit")));
    }
    let (provider_giveup, _c2, _d2) = setup_provider(fake_giveup.clone(), fast_config());
    let err = provider_giveup
        .start_batch(single.clone())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("429"));
    assert!(fake_giveup.lock().interaction_requests.is_empty());

    // 500, 503, 504 und 400 werden NIEMALS wiederholt
    for code in [500, 503, 504, 400] {
        let fake_no_retry = Arc::new(FakeGeminiTransport::default());
        fake_no_retry
            .lock()
            .interaction_create_errors
            .push_back(Some(GeminiApiError::http_status(code, "Fehler")));
        let (p, _c, _d) = setup_provider(fake_no_retry.clone(), fast_config());
        let err = p.start_batch(single.clone()).await.unwrap_err();
        assert!(err.to_string().contains(&code.to_string()));
        assert!(fake_no_retry.lock().interaction_create_errors.is_empty());
    }

    // Scheitert Prompt 2 von 3, wird Prompt 1 sofort abgebrochen
    let fake_rollback = Arc::new(FakeGeminiTransport::default());
    fake_rollback
        .lock()
        .interaction_create_errors
        .push_back(None);
    fake_rollback
        .lock()
        .interaction_create_errors
        .push_back(Some(GeminiApiError::http_status(400, "ungültig")));
    let (p_rb, _c_rb, _d_rb) = setup_provider(fake_rollback.clone(), fast_config());
    let mut three = req;
    three.prompts = vec!["P1".to_string(), "P2".to_string(), "P3".to_string()];
    let rb_err = p_rb.start_batch(three).await.unwrap_err();
    assert!(rb_err.to_string().contains("Prompt 2 von 3"));
    assert_eq!(
        fake_rollback.lock().cancelled_interactions,
        vec!["v1_fake000001"]
    );
}

#[tokio::test]
async fn background_poll_aggregates_partial_results_404_long_decode_and_cancel() {
    let fake = Arc::new(FakeGeminiTransport::default());
    fake.lock()
        .interaction_get_responses
        .entry("v1_a".to_string())
        .or_default()
        .push_back(Ok(json!({
            "id": "v1_a",
            "status": "completed",
            "model": "gemini-4-carbon",
            "steps": [
                { "type": "user_input", "content": [{ "type": "text", "text": "Frage" }] },
                { "type": "thought", "signature": "sig" },
                { "type": "model_output", "content": [{ "type": "text", "text": "Teil 1" }] },
                { "type": "model_output", "content": [{ "type": "text", "text": "Teil 2" }] }
            ],
            "usage": { "total_input_tokens": 500, "total_output_tokens": 20, "total_thought_tokens": 10 }
        })));
    fake.lock()
        .interaction_get_responses
        .entry("v1_b".to_string())
        .or_default()
        .push_back(Ok(json!({ "id": "v1_b", "status": "queued" })));

    let (provider, _cache, _dir) = setup_provider(fake.clone(), fast_config());
    let mut interactions = BTreeMap::new();
    interactions.insert("prompt-1".to_string(), "v1_a".to_string());
    interactions.insert("prompt-2".to_string(), "v1_b".to_string());
    let mut prompts = BTreeMap::new();
    prompts.insert("prompt-1".to_string(), "Eins".to_string());
    prompts.insert("prompt-2".to_string(), "Zwei".to_string());
    let handle = BatchJobHandle::background("bg-test", interactions.clone(), prompts.clone());

    let first = provider.poll_batch(&handle).await.unwrap();
    assert_eq!(first.status, JobStatus::Running);
    assert_eq!(first.provider_state, "in_progress");
    let first_rows = first.rows.unwrap();
    assert_eq!(first_rows.len(), 1);
    assert_eq!(first_rows[0].text, "Teil 1Teil 2"); // Long-Decode-Hops ohne Trenner

    // Zweiter Poll mit known_rows: v1_a wird nicht erneut abgerufen, v1_b liefert 404 -> Fehlerzeile
    fake.lock()
        .interaction_get_responses
        .entry("v1_b".to_string())
        .or_default()
        .push_back(Err(GeminiApiError::http_status(404, "missing")));
    let second = provider
        .poll_batch(&handle.clone().with_known_rows(first_rows))
        .await
        .unwrap();
    assert_eq!(second.status, JobStatus::Succeeded);
    assert_eq!(fake.lock().interaction_gets, vec!["v1_a", "v1_b", "v1_b"]);
    let rows2 = second.rows.unwrap();
    assert!(
        rows2[1]
            .error
            .as_ref()
            .unwrap()
            .as_str()
            .unwrap()
            .contains("nicht mehr")
    );

    // 403 wird nach oben durchgereicht
    fake.lock()
        .interaction_get_responses
        .entry("v1_b".to_string())
        .or_default()
        .push_back(Err(GeminiApiError::http_status(403, "Verboten")));
    assert!(provider.poll_batch(&handle).await.is_err());

    // Alle failed -> Status Failed; alle cancelled -> Status Cancelled
    let fail_payload = json!({ "status": "failed", "errors": [{ "message": "Boom" }] });
    let cancel_payload = json!({ "status": "cancelled" });
    for (payload, expected_status, expected_state) in [
        (fail_payload, JobStatus::Failed, "failed"),
        (cancel_payload, JobStatus::Cancelled, "cancelled"),
    ] {
        fake.lock()
            .interaction_get_responses
            .entry("v1_a".to_string())
            .or_default()
            .push_back(Ok(payload.clone()));
        fake.lock()
            .interaction_get_responses
            .entry("v1_b".to_string())
            .or_default()
            .push_back(Ok(payload));
        let res = provider.poll_batch(&handle).await.unwrap();
        assert_eq!(res.status, expected_status);
        assert_eq!(res.provider_state, expected_state);
    }

    // Cancel: Teilerfolg ist Ok(()), Totalfehler ist Err
    fake.lock().interaction_cancel_errors.insert(
        "v1_a".to_string(),
        GeminiApiError::http_status(400, "beendet"),
    );
    provider.cancel_batch(&handle).await.unwrap();
    assert_eq!(fake.lock().cancelled_interactions, vec!["v1_b"]);

    fake.lock().interaction_cancel_errors.insert(
        "v1_b".to_string(),
        GeminiApiError::http_status(400, "beendet"),
    );
    assert!(provider.cancel_batch(&handle).await.is_err());
}

#[test]
fn interaction_parser_matches_real_issue_131_shape_and_settled_rows() {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = ArtifactStore::new(dir.path());
    let png_b64 = b64(PNG_BYTES);
    let payload = json!({
        "id": "v1_real_131",
        "status": "completed",
        "model": "gemini-4-hydrogen",
        "output_image": { "type": "image", "mime_type": "image/png", "data": png_b64 },
        "output_text": "Diagramm.",
        "steps": [
            { "type": "user_input", "content": [{ "type": "image", "mime_type": "image/png", "data": b64(JPG_BYTES) }] },
            { "type": "code_execution_call", "id": "call_1", "arguments": { "code": "plt.show()" } },
            { "type": "code_execution_result", "call_id": "call_1", "result": "", "is_error": false },
            { "type": "model_output", "content": [
                { "type": "image", "mime_type": "image/png", "data": png_b64 },
                { "type": "image", "mime_type": "image/png", "data": png_b64 }
            ]},
            { "type": "model_output", "content": [{ "type": "text", "text": "Hier ist das Diagramm." }] }
        ],
        "usage": {
            "total_input_tokens": 256,
            "total_cached_tokens": 0,
            "total_output_tokens": 137,
            "total_thought_tokens": 152,
            "total_tool_use_tokens": 2908
        }
    });
    let row = parse_interaction(
        &payload,
        "prompt-1",
        &BTreeMap::new(),
        Some((&artifacts, "bg-131")),
    );
    assert_eq!(row.files.len(), 1);
    assert_eq!(row.files[0].name.as_deref(), Some("bild-1.png"));
    assert_eq!(row.text, "Hier ist das Diagramm.");
    assert_eq!(row.usage.tool, 2908);
    assert!(row.error.is_none());
    assert!(!serde_json::to_string(&row).unwrap().contains(&png_b64));

    // incomplete -> MAX_TOKENS
    let incomplete = parse_interaction(
        &json!({ "status": "incomplete" }),
        "prompt-1",
        &BTreeMap::new(),
        None,
    );
    assert_eq!(incomplete.finish, "MAX_TOKENS");
    assert!(incomplete.error.is_some());

    // Fehler-Deduplizierung
    let errs = interaction_errors(&json!({
        "errors": [{ "message": "Doppelt" }, { "code": "nur_code" }, "Text", null],
        "steps": [{ "error": { "message": "Doppelt" } }, { "error": "Schritt" }]
    }));
    assert_eq!(errs, "Doppelt; nur_code; Text; Schritt");

    // settled_rows lässt Zeilen mit Artefakt-Fehlern bewusst weg
    let good = row.clone();
    let bad = JobRow {
        key: "prompt-2".to_string(),
        prompt: String::new(),
        text: String::new(),
        thinking: None,
        model: String::new(),
        finish: "STOP".to_string(),
        usage: TokenUsage::default(),
        error: None,
        secs: None,
        files: vec![RowFile {
            id: "f1".to_string(),
            name: None,
            path: None,
            size: None,
            error: Some("Platte voll".to_string()),
        }],
        replay_steps: Vec::new(),
    };
    let settled = settled_rows(&[good, bad]);
    assert!(settled.contains_key("prompt-1"));
    assert!(!settled.contains_key("prompt-2"));
}

// ---------- Auto-Naming & Validierung ----------

#[tokio::test]
async fn auto_naming_and_start_validation() {
    let fake = Arc::new(FakeGeminiTransport::default());
    let (provider, _cache, _dir) = setup_provider(fake.clone(), fast_config());
    let cfg = AutoNameConfig::default();

    let name = provider
        .generate_job_name(&["Erkläre Kapitel 3.".to_string()], &cfg)
        .await
        .unwrap();
    assert_eq!(name, "Kapitel 3 erklärt");
    let (model, body) = {
        let guard = fake.lock();
        guard.name_calls[0].clone()
    };
    assert_eq!(model, DEFAULT_NAME_MODEL);
    assert_eq!(
        body["system_instruction"]["parts"][0]["text"],
        NAME_INSTRUCTION
    );
    assert_eq!(
        body["generation_config"]["max_output_tokens"],
        NAME_MAX_OUTPUT_TOKENS
    );

    // Leerer Prompt löst keinen API-Aufruf aus
    let empty = provider
        .generate_job_name(&["  ".to_string()], &cfg)
        .await
        .unwrap();
    assert_eq!(empty, "");
    assert_eq!(fake.lock().name_calls.len(), 1);

    // choose_job_label: eingetippter Name gewinnt; Fehler fällt auf Standardname zurück
    let typed = provider
        .choose_job_label(
            "  Fixer Name ",
            Provider::Gemini,
            ExecutionMode::Batch,
            &["P".into()],
            true,
            &cfg,
        )
        .await;
    assert_eq!(typed.label, "Fixer Name");
    assert!(!typed.generated);

    fake.lock().name_response = Some(Err(GeminiApiError::http_status(429, "Quota")));
    let fallback = provider
        .choose_job_label(
            "",
            Provider::Gemini,
            ExecutionMode::Batch,
            &["P".into()],
            true,
            &cfg,
        )
        .await;
    assert!(fallback.label.starts_with("gemini-"));
    assert!(!fallback.generated);
    assert!(fallback.warning.unwrap().contains("429"));

    // Start-Validierung
    let mut bad_req = sample_request(ExecutionMode::LiveChat);
    assert!(matches!(
        provider.start_batch(bad_req.clone()).await,
        Err(CoreError::Validation(_))
    ));
    bad_req.mode = ExecutionMode::Batch;
    bad_req.prompts.clear();
    assert!(provider.start_batch(bad_req.clone()).await.is_err());
    bad_req.prompts = vec!["P".to_string()];
    bad_req.max_output_tokens = 0;
    assert!(provider.start_batch(bad_req.clone()).await.is_err());
    bad_req.max_output_tokens = 100;
    bad_req.model.clear();
    assert!(provider.start_batch(bad_req).await.is_err());
}

// ---------- Lokaler HTTP-Server-Test gegen GeminiHttpTransport ----------

#[derive(Clone)]
struct CapturedRequest {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> Option<CapturedRequest> {
    let mut buf = Vec::new();
    let mut temp = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut temp).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&temp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end - 4]);
    let mut lines = head.lines();
    let request_line = lines.next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = BTreeMap::new();
    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_len = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }
    while buf.len() - header_end < content_len {
        let n = stream.read(&mut temp).await.ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&temp[..n]);
    }
    let body = buf[header_end..header_end + content_len].to_vec();
    Some(CapturedRequest {
        method,
        target,
        headers,
        body,
    })
}

async fn write_http_response(
    stream: &mut tokio::net::TcpStream,
    status: &str,
    extra_headers: &[(&str, &str)],
    content_type: &str,
    body: &[u8],
) {
    let mut raw = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        raw.push_str(&format!("{k}: {v}\r\n"));
    }
    raw.push_str("\r\n");
    let _ = stream.write_all(raw.as_bytes()).await;
    let _ = stream.write_all(body).await;
    let _ = stream.flush().await;
}

fn json_reply(
    status: &'static str,
    value: Value,
) -> (&'static str, &'static str, Vec<u8>, Option<String>) {
    (
        status,
        "application/json",
        value.to_string().into_bytes(),
        None,
    )
}

async fn respond_mock_gemini(
    stream: &mut tokio::net::TcpStream,
    req: &CapturedRequest,
    base_url: &str,
    fake_key: &str,
) {
    let (status, content_type, body, upload_url) = match (req.method.as_str(), req.target.as_str())
    {
        ("POST", "/upload/v1beta/files") => (
            "200 OK",
            "application/json",
            b"{}".to_vec(),
            Some(format!("{base_url}/upload-session/abc")),
        ),
        ("POST", "/upload-session/abc") => json_reply(
            "200 OK",
            json!({ "file": { "name": "files/http1", "uri": format!("{base_url}/v1beta/files/http1"), "mimeType": "text/plain", "state": "ACTIVE" } }),
        ),
        ("GET", "/v1beta/files/http1") => json_reply(
            "200 OK",
            json!({ "name": "files/http1", "state": "ACTIVE" }),
        ),
        ("POST", "/v1beta/models/gemini-4-carbon:batchGenerateContent") => json_reply(
            "200 OK",
            json!({ "name": "batches/httpbatch1", "metadata": { "state": "BATCH_STATE_PENDING", "model": "models/gemini-4-carbon" } }),
        ),
        ("GET", "/v1beta/batches/httpbatch1") => json_reply(
            "200 OK",
            json!({ "name": "batches/httpbatch1", "metadata": { "state": "BATCH_STATE_SUCCEEDED", "model": "models/gemini-4-carbon", "output": { "responsesFile": "files/outhttp1" } } }),
        ),
        ("GET", "/download/v1beta/files/outhttp1:download?alt=media") => {
            ("200 OK", "application/jsonl", b"jsonl-ok".to_vec(), None)
        }
        ("POST", "/v1beta/batches/httpbatch1:cancel") => json_reply("200 OK", json!({})),
        ("POST", "/v1beta/interactions") => json_reply(
            "200 OK",
            json!({ "id": "v1_http1", "status": "in_progress" }),
        ),
        ("GET", "/v1beta/interactions/v1_http1") => {
            json_reply("200 OK", json!({ "id": "v1_http1", "status": "completed" }))
        }
        ("POST", "/v1beta/interactions/v1_http1/cancel") => {
            json_reply("200 OK", json!({ "id": "v1_http1", "status": "cancelled" }))
        }
        ("POST", "/v1beta/models/gemini-3.5-flash-lite:generateContent") => json_reply(
            "401 Unauthorized",
            json!({ "error": { "message": format!("Bad key {fake_key}") } }),
        ),
        _ => (
            "404 Not Found",
            "text/plain",
            b"unexpected route".to_vec(),
            None,
        ),
    };
    if let Some(url) = upload_url {
        write_http_response(
            stream,
            status,
            &[("X-Goog-Upload-URL", &url)],
            content_type,
            &body,
        )
        .await;
    } else {
        write_http_response(stream, status, &[], content_type, &body).await;
    }
}

#[tokio::test]
async fn http_transport_exercises_all_endpoints_headers_and_secret_masking() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let base_for_srv = base_url.clone();
    let captured: Arc<Mutex<Vec<CapturedRequest>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_srv = captured.clone();
    let fake_key = "AIzaSyFakeSecretKeyForHttpTest123456";
    let key_for_srv = fake_key.to_string();

    let server = tokio::spawn(async move {
        for _ in 0..11 {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let Some(req) = read_http_request(&mut stream).await else {
                continue;
            };
            captured_srv.lock().unwrap().push(req.clone());
            respond_mock_gemini(&mut stream, &req, &base_for_srv, &key_for_srv).await;
        }
    });

    let transport = GeminiHttpTransport::new(
        fake_key,
        &base_url,
        &HttpClientConfig::default().without_ipv4_first(),
        &HttpClientConfig::quick().without_ipv4_first(),
    )
    .unwrap();

    let up = transport
        .upload_file("notiz.txt", b"hallo", "text/plain")
        .await
        .unwrap();
    assert_eq!(up.name, "files/http1");
    let fetched = transport.get_file("files/http1").await.unwrap();
    assert!(fetched.is_active());
    let batch = transport
        .create_batch("gemini-4-carbon", "files/http1", "Lauf")
        .await
        .unwrap();
    assert_eq!(batch.state, "JOB_STATE_PENDING");
    let polled = transport.get_batch("batches/httpbatch1").await.unwrap();
    assert_eq!(polled.state, "JOB_STATE_SUCCEEDED");
    assert_eq!(polled.responses_file.as_deref(), Some("files/outhttp1"));
    assert_eq!(
        transport.download_file("files/outhttp1").await.unwrap(),
        b"jsonl-ok"
    );
    transport.cancel_batch("batches/httpbatch1").await.unwrap();
    let created_int = transport
        .create_interaction(json!({ "model": "gemini-4-carbon", "background": true }))
        .await
        .unwrap();
    assert_eq!(created_int["id"], "v1_http1");
    let got_int = transport.get_interaction("v1_http1").await.unwrap();
    assert_eq!(got_int["status"], "completed");
    transport.cancel_interaction("v1_http1").await.unwrap();
    let err = transport
        .generate_content_quick("gemini-3.5-flash-lite", json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.status_code, Some(401));
    assert!(!err.to_string().contains(fake_key));
    assert!(err.to_string().contains("***"));

    server.await.unwrap();

    let log = captured.lock().unwrap();
    assert_eq!(log.len(), 11);
    for req in log.iter() {
        assert!(!req.target.contains("key="));
        assert!(!req.target.contains(fake_key));
        assert_eq!(
            req.headers.get("x-goog-api-key").map(String::as_str),
            Some(fake_key)
        );
    }
    assert_eq!(
        log[0]
            .headers
            .get("x-goog-upload-protocol")
            .map(String::as_str),
        Some("resumable")
    );
    assert_eq!(
        log[0]
            .headers
            .get("x-goog-upload-command")
            .map(String::as_str),
        Some("start")
    );
    assert_eq!(
        log[1]
            .headers
            .get("x-goog-upload-command")
            .map(String::as_str),
        Some("upload, finalize")
    );
    assert_eq!(log[1].body, b"hallo");
    assert_eq!(log[9].target, "/v1beta/interactions/v1_http1/cancel");
}
