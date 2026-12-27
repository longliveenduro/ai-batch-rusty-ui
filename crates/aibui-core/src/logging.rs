//! Strukturiertes Logging (`tracing`) mit verbindlicher Secret-Maskierung.
//!
//! Analog `ai-batch-ui/src/aibui/logs.py` gelangen API-Keys, OAuth-Tokens,
//! Bearer-Header und API-Key-Query-Parameter niemals unmaskiert in Terminal-
//! oder Dateiprotokolle. Prompts und Dateiinhalte dürfen grundsätzlich nicht
//! übergeben werden.

use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use regex::Regex;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

/// Dateiname des rotierenden Anwendungsprotokolls unter `<data_dir>/logs/`.
pub const LOG_FILE_NAME: &str = "ai-batch-rusty-ui.log";

/// Maximale Größe einer einzelnen Logdatei vor der Rotation (1 MB).
pub const LOG_MAX_BYTES: u64 = 1_000_000;

/// Anzahl aufbewahrter rotierter Backup-Dateien (`.1` bis `.3`).
pub const LOG_BACKUPS: usize = 3;

/// Standard-Filter für `tracing`, falls `RUST_LOG` nicht gesetzt ist.
pub const DEFAULT_LOG_FILTER: &str = "aibui_core=info,aibui_desktop_lib=info,warn";

/// Ergebnis der Logging-Initialisierung (zeigt Fallback ohne App-Abbruch an).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoggingInitReport {
    pub log_file: Option<PathBuf>,
    pub warning: Option<String>,
}

fn secret_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            (
                Regex::new(r"(?i)(x-api-key|x-goog-api-key)(\s*[:=]\s*[\x22']?)([^\s,;'\x22&]+)")
                    .expect("gültiges Header-Regex"),
                "${1}${2}***",
            ),
            (
                Regex::new(r"([?&]key=)([^&\s'\x22]+)").expect("gültiges Query-Regex"),
                "${1}***",
            ),
            (
                Regex::new(r"(?i:bearer)\s+[A-Za-z0-9._~+/\-]{16,}=*")
                    .expect("gültiges Bearer-Regex"),
                "***",
            ),
            (
                Regex::new(r"(^|[^A-Za-z0-9_])AIza[0-9A-Za-z_\-]{20,}")
                    .expect("gültiges Google-Key-Regex"),
                "${1}***",
            ),
            (
                Regex::new(r"(^|[^A-Za-z0-9_])AQ\.[0-9A-Za-z_\-]{20,}")
                    .expect("gültiges Google-AQ-Key-Regex"),
                "${1}***",
            ),
            (
                Regex::new(r"(^|[^A-Za-z0-9_])sk-[A-Za-z0-9_\-]{16,}")
                    .expect("gültiges sk-Key-Regex"),
                "${1}***",
            ),
            (
                Regex::new(r"(^|[^A-Za-z0-9_])ya29\.[0-9A-Za-z_\-]{20,}")
                    .expect("gültiges OAuth-Token-Regex"),
                "${1}***",
            ),
            (
                Regex::new(r"(^|[^A-Za-z0-9_])1//[0-9A-Za-z_\-]{20,}")
                    .expect("gültiges Refresh-Token-Regex"),
                "${1}***",
            ),
            (
                Regex::new(r"(^|[^A-Za-z0-9_])GOCSPX-[0-9A-Za-z_\-]{12,}")
                    .expect("gültiges OAuth-Client-Secret-Regex"),
                "${1}***",
            ),
            (
                Regex::new(
                    r#"([?&](?:code|code_verifier|refresh_token|access_token|client_secret)=)([^&\s'"\r\n]+)"#,
                )
                .expect("gültiges OAuth-Query-Regex"),
                "${1}***",
            ),
            (
                Regex::new(
                    r#"(?i)([\x22']?(?:access_token|refresh_token|client_secret|code_verifier|id_token)[\x22']?\s*[:=]\s*[\x22']?)([^\s,;'\x22&}]+)"#,
                )
                .expect("gültiges OAuth-Field-Regex"),
                "${1}***",
            ),
        ]
    })
}

/// Ersetzt bekannte API-Key- und Token-Muster im Text durch `***`.
pub fn mask_secrets(text: &str) -> String {
    let mut masked = text.to_string();
    for (pattern, replacement) in secret_patterns() {
        if let Cow::Owned(replaced) = pattern.replace_all(&masked, *replacement) {
            masked = replaced;
        }
    }
    masked
}

/// Formatiert eine Dateigröße in Byte kurz für das Protokoll (`812 B`, `412 KB`, `1.5 MB`).
pub fn size_text(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * KIB;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", bytes as f64 / KIB)
    } else {
        format!("{:.1} MB", bytes as f64 / MIB)
    }
}

struct RotatingState {
    path: PathBuf,
    max_bytes: u64,
    backups: usize,
    current_size: u64,
    file: Option<File>,
}

impl RotatingState {
    fn open_append(path: &Path) -> io::Result<(File, u64)> {
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let len = file.metadata()?.len();
        Ok((file, len))
    }

    fn backup_path(&self, index: usize) -> PathBuf {
        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| LOG_FILE_NAME.to_string());
        self.path.with_file_name(format!("{name}.{index}"))
    }

    fn remove_if_exists(path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    fn rename_if_exists(from: &Path, to: &Path) -> io::Result<()> {
        match fs::rename(from, to) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        if self.backups == 0 {
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.path)?;
            self.file = Some(file);
            self.current_size = 0;
            return Ok(());
        }

        Self::remove_if_exists(&self.backup_path(self.backups))?;
        for idx in (1..self.backups).rev() {
            Self::rename_if_exists(&self.backup_path(idx), &self.backup_path(idx + 1))?;
        }
        Self::rename_if_exists(&self.path, &self.backup_path(1))?;

        let (file, len) = Self::open_append(&self.path)?;
        self.file = Some(file);
        self.current_size = len;
        Ok(())
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        let projected = self.current_size.saturating_add(bytes.len() as u64);
        if self.current_size > 0 && projected > self.max_bytes {
            self.rotate()?;
        }
        if self.file.is_none() {
            let (file, len) = Self::open_append(&self.path)?;
            self.file = Some(file);
            self.current_size = len;
        }
        if let Some(ref mut file) = self.file {
            file.write_all(bytes)?;
            self.current_size = self.current_size.saturating_add(bytes.len() as u64);
        }
        Ok(())
    }
}

/// Thread-sicherer, größenbasierter Datei-Writer mit Backup-Rotation (`.1` bis `.N`).
#[derive(Clone)]
pub(crate) struct RotatingFileWriter {
    state: Arc<Mutex<RotatingState>>,
}

impl RotatingFileWriter {
    pub(crate) fn open(path: PathBuf, max_bytes: u64, backups: usize) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let (file, current_size) = RotatingState::open_append(&path)?;
        Ok(Self {
            state: Arc::new(Mutex::new(RotatingState {
                path,
                max_bytes: max_bytes.max(1),
                backups,
                current_size,
                file: Some(file),
            })),
        })
    }
}

impl Write for RotatingFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.write_bytes(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref mut file) = guard.file {
            file.flush()?;
        }
        Ok(())
    }
}

/// `MakeWriter`-Wrapper, der jede vollständige Logzeile vor der Ausgabe maskiert.
#[derive(Clone)]
pub struct MaskingMakeWriter<M> {
    inner: M,
}

impl<M> MaskingMakeWriter<M> {
    pub fn new(inner: M) -> Self {
        Self { inner }
    }
}

impl<'a, M> MakeWriter<'a> for MaskingMakeWriter<M>
where
    M: MakeWriter<'a>,
{
    type Writer = MaskingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        MaskingWriter {
            inner: self.inner.make_writer(),
            buffer: Vec::new(),
        }
    }
}

/// Puffert einzelne Schreibaufrufe bis zum Zeilenende, damit über mehrere
/// `write()`-Aufrufe verteilte Tokens zuverlässig maskiert werden.
pub struct MaskingWriter<W: Write> {
    inner: W,
    buffer: Vec<u8>,
}

impl<W: Write> MaskingWriter<W> {
    fn flush_upto(&mut self, end: usize) -> io::Result<()> {
        if end == 0 {
            return Ok(());
        }
        let chunk: Vec<u8> = self.buffer.drain(..end).collect();
        let text = String::from_utf8_lossy(&chunk);
        let masked = mask_secrets(&text);
        self.inner.write_all(masked.as_bytes())
    }

    fn flush_buffer(&mut self) -> io::Result<()> {
        let len = self.buffer.len();
        self.flush_upto(len)
    }
}

impl<W: Write> Write for MaskingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        if let Some(pos) = self.buffer.iter().rposition(|b| *b == b'\n') {
            self.flush_upto(pos + 1)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buffer()?;
        self.inner.flush()
    }
}

impl<W: Write> Drop for MaskingWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush_buffer();
    }
}

#[derive(Clone)]
struct TeeMakeWriter {
    file: Option<RotatingFileWriter>,
}

impl<'a> MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            stderr: io::stderr(),
            file: self.file.clone(),
        }
    }
}

struct TeeWriter {
    stderr: io::Stderr,
    file: Option<RotatingFileWriter>,
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let _ = self.stderr.write_all(buf);
        if let Some(ref mut file) = self.file {
            let _ = file.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = self.stderr.flush();
        if let Some(ref mut file) = self.file {
            let _ = file.flush();
        }
        Ok(())
    }
}

/// Erstellt einen `tracing`-Subscriber mit Secret-Maskierung (ohne ANSI-Farben).
///
/// Eignet sich für Offline-Unit-Tests mit `tracing::subscriber::with_default`.
pub fn build_masked_subscriber<M>(
    make_writer: M,
    filter: &str,
) -> impl tracing::Subscriber + Send + Sync
where
    M: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    let env_filter = EnvFilter::try_new(filter).unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_ansi(false)
        .with_writer(MaskingMakeWriter::new(make_writer))
        .finish()
}

/// Richtet das globale `tracing`-Logging (Terminal + rotierende Datei) idempotent ein.
///
/// Ein fehlgeschlagener Dateizugriff verhindert niemals den App-Start: Es bleibt
/// die Ausgabe auf `stderr`, und der Grund steht in `LoggingInitReport::warning`.
pub fn init_logging(logs_dir: &Path) -> LoggingInitReport {
    let target = logs_dir.join(LOG_FILE_NAME);
    let (file_writer, log_file, warning) = match RotatingFileWriter::open(
        target.clone(),
        LOG_MAX_BYTES,
        LOG_BACKUPS,
    ) {
        Ok(writer) => (Some(writer), Some(target.clone()), None),
        Err(err) => (
            None,
            None,
            Some(format!(
                "Die Protokolldatei {} lässt sich nicht anlegen ({err}). Meldungen erscheinen nur auf stderr.",
                target.display()
            )),
        ),
    };

    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER));
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(MaskingMakeWriter::new(TeeMakeWriter { file: file_writer }))
        .finish();

    if tracing::subscriber::set_global_default(subscriber).is_ok() {
        if let Some(ref msg) = warning {
            tracing::warn!("{msg}");
        }
        let dest = log_file
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "stderr".to_string());
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            target = %dest,
            "Logging initialisiert"
        );
    }

    LoggingInitReport { log_file, warning }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    impl SharedBuffer {
        fn contents(&self) -> String {
            let guard = self.0.lock().unwrap();
            String::from_utf8_lossy(&guard).into_owned()
        }
    }

    struct BufferGuard(Arc<Mutex<Vec<u8>>>);

    impl Write for BufferGuard {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for SharedBuffer {
        type Writer = BufferGuard;

        fn make_writer(&'a self) -> Self::Writer {
            BufferGuard(self.0.clone())
        }
    }

    #[test]
    fn masks_all_known_secret_formats_and_keeps_normal_text() {
        let google_key = "AIzaSyTestDummyKey1234567890abcdef";
        let google_aq_key = "AQ.DummyTestKey1234567890abcdefXYZ";
        let openai_key = "sk-proj-1234567890abcdefXYZ";
        let oauth = "ya29.a0ARrdaM_dummy_token_1234567890";
        let bearer = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";
        let input = format!(
            "g={google_key},{google_aq_key},{openai_key} o={oauth} Authorization: Bearer {bearer} \
             x-api-key: custom-secret-999 x-goog-api-key=goog-val-42 \
             https://example.test/v1?key={google_key}&alt=json \
             service=task-management-service-1234567890"
        );

        let masked = mask_secrets(&input);
        assert!(!masked.contains(google_key));
        assert!(!masked.contains(google_aq_key));
        assert!(!masked.contains(openai_key));
        assert!(!masked.contains(oauth));
        assert!(!masked.contains(bearer));
        assert!(!masked.contains("custom-secret-999"));
        assert!(!masked.contains("goog-val-42"));
        assert!(masked.contains("task-management-service-1234567890"));
        assert!(masked.contains("?key=***&alt=json"));
        assert!(masked.contains("x-api-key: ***"));
        assert!(masked.contains("x-goog-api-key=***"));
    }

    #[test]
    fn masks_oauth_secrets_and_preserves_harmless_oauth_parameters() {
        let refresh = "1//0gABCDEF1234567890abcdefghijk";
        let client_secret = "GOCSPX-TestSecretValue987654";
        let code = "4/0AY0e-g7DummyAuthCode";
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let access = "ya29.a0ARrdaM_dummy_token_1234567890";
        let id_tok = "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.payload.sig";
        let input = format!(
            "refresh={refresh} secret={client_secret} \
             https://localhost:1234/?code={code}&state=xyz&access_type=offline&code_challenge_method=S256&response_type=code&error=access_denied&grant_type=authorization_code \
             &code_verifier={verifier}&refresh_token=raw-ref&access_token=raw-acc&client_secret=raw-sec \
             {{\"access_token\":\"{access}\",\"refresh_token\":\"alt-ref\",\"client_secret\":\"alt-sec\",\"code_verifier\":\"alt-ver\",\"id_token\":\"{id_tok}\"}}"
        );

        let masked = mask_secrets(&input);
        for secret in [
            refresh,
            client_secret,
            code,
            verifier,
            access,
            id_tok,
            "raw-ref",
            "raw-acc",
            "raw-sec",
            "alt-ref",
            "alt-sec",
            "alt-ver",
        ] {
            assert!(!masked.contains(secret), "Secret nicht maskiert: {secret}");
        }
        for safe in [
            "access_type=offline",
            "code_challenge_method=S256",
            "response_type=code",
            "error=access_denied",
            "grant_type=authorization_code",
            "state=xyz",
        ] {
            assert!(
                masked.contains(safe),
                "Harmloser Parameter wurde verfälscht: {safe}"
            );
        }
    }

    #[test]
    fn size_text_formats_bytes_kilobytes_and_megabytes() {
        assert_eq!(size_text(0), "0 B");
        assert_eq!(size_text(812), "812 B");
        assert_eq!(size_text(2048), "2 KB");
        assert_eq!(size_text(1_572_864), "1.5 MB");
    }

    #[test]
    fn tracing_subscriber_masks_secrets_in_events() {
        let buffer = SharedBuffer::default();
        let subscriber = build_masked_subscriber(buffer.clone(), "info");
        let fake_key = "sk-ant-api03-secretvalue1234567890";
        let fake_google = "AIzaSySecretGoogleKey0987654321abcd";

        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(api_key = fake_key, "Anfrage fehlgeschlagen");
            tracing::error!("Header x-goog-api-key: {fake_google}");
        });

        let output = buffer.contents();
        assert!(!output.contains(fake_key));
        assert!(!output.contains(fake_google));
        assert!(output.contains("***"));
        assert!(output.contains("Anfrage fehlgeschlagen"));
    }

    #[test]
    fn rotating_file_writer_rotates_and_respects_backup_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_FILE_NAME);
        let raw_writer = RotatingFileWriter::open(path.clone(), 40, 3).unwrap();
        let mut masked = MaskingWriter {
            inner: raw_writer,
            buffer: Vec::new(),
        };

        for idx in 0..16 {
            writeln!(masked, "zeile-{idx:02}-sk-1234567890abcdefghij").unwrap();
        }
        masked.flush().unwrap();

        assert!(path.exists());
        assert!(dir.path().join(format!("{LOG_FILE_NAME}.1")).exists());
        assert!(dir.path().join(format!("{LOG_FILE_NAME}.2")).exists());
        assert!(dir.path().join(format!("{LOG_FILE_NAME}.3")).exists());
        assert!(!dir.path().join(format!("{LOG_FILE_NAME}.4")).exists());

        let content = fs::read_to_string(&path).unwrap();
        assert!(!content.contains("sk-1234567890abcdefghij"));
        assert!(content.contains("***"));
    }
}
