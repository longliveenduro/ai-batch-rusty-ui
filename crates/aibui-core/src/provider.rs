//! Anbieter, Betriebsarten, Dateityp-Validierung und asynchrone Provider-Traits.
//!
//! Ab Meilenstein M2 docken hier die konkreten `reqwest`-Clients für Gemini
//! (Batch & Hintergrund/Long Decode), OpenAI (Batch) und Claude (Message Batches)
//! an; in M4 folgt die Implementierung von [`LiveChatProvider`].

use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;

use crate::CoreError;
use crate::records::{JobEntry, JobRow, JobStatus, RowFile};

/// Unterstützte Online-Anbieter (keine lokalen Modelle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Gemini,
    #[serde(rename = "openai")]
    OpenAi,
    Claude,
}

impl Provider {
    /// Alle unterstützten Anbieter in der Reihenfolge der Seitenleiste.
    pub const ALL: [Provider; 3] = [Provider::Gemini, Provider::OpenAi, Provider::Claude];

    /// Anzeigename (identisch zu den Werten in `ai-batch-ui`).
    pub const fn display_name(self) -> &'static str {
        match self {
            Provider::Gemini => "Gemini",
            Provider::OpenAi => "OpenAI",
            Provider::Claude => "Claude",
        }
    }

    /// Name der zugehörigen Umgebungsvariable für den API-Key.
    pub const fn env_var_name(self) -> &'static str {
        match self {
            Provider::Gemini => "GEMINI_API_KEY",
            Provider::OpenAi => "OPENAI_API_KEY",
            Provider::Claude => "ANTHROPIC_API_KEY",
        }
    }

    /// Schlüsselname im Ubuntu-Schlüsselbund (Secret Service).
    pub const fn keyring_account(self) -> &'static str {
        match self {
            Provider::Gemini => "gemini-api-key",
            Provider::OpenAi => "openai-api-key",
            Provider::Claude => "anthropic-api-key",
        }
    }

    /// Tolerantes Parsen ohne Beachtung von Groß-/Kleinschreibung.
    pub fn from_name_ci(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "gemini" | "google" => Some(Provider::Gemini),
            "openai" => Some(Provider::OpenAi),
            "claude" | "anthropic" => Some(Provider::Claude),
            _ => None,
        }
    }
}

/// Betriebsart einer Anfrage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// Asynchroner Batch-Lauf (50 % Rabatt, Ergebnis nach Minuten bis 24 h).
    #[default]
    Batch,
    /// Hintergrund-Interaktion (nur Gemini, Long Decode bis 1.048.576 Token, Standardpreis).
    Background,
    /// Direkter Streaming-Chat (architektonisch vorbereitet, geplant für Meilenstein M4).
    LiveChat,
}

impl ExecutionMode {
    pub const fn display_name(self) -> &'static str {
        match self {
            ExecutionMode::Batch => "Batch (50 % Rabatt)",
            ExecutionMode::Background => "Hintergrund (Long Decode)",
            ExecutionMode::LiveChat => "Live-Chat (Streaming)",
        }
    }

    pub const fn as_legacy_str(self) -> &'static str {
        match self {
            ExecutionMode::Batch => "batch",
            ExecutionMode::Background => "background",
            ExecutionMode::LiveChat => "live_chat",
        }
    }
}

/// Grobkategorie einer angehängten Datei (analog `ai-batch-ui/src/aibui/files.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    Document,
    Image,
    Audio,
    Video,
}

impl FileKind {
    pub const fn label_de(self) -> &'static str {
        match self {
            FileKind::Document => "Dokumente",
            FileKind::Image => "Bilder",
            FileKind::Audio => "Audio",
            FileKind::Video => "Video",
        }
    }

    /// Inhaltstyp-Name für die Gemini Interactions API.
    pub const fn as_interaction_type(self) -> &'static str {
        match self {
            FileKind::Document => "document",
            FileKind::Image => "image",
            FileKind::Audio => "audio",
            FileKind::Video => "video",
        }
    }
}

/// Bestimmt die Dateikategorie anhand eines MIME-Typs (Fallback: [`FileKind::Document`]).
pub fn mime_kind(mime: &str) -> FileKind {
    match mime
        .trim()
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "image" => FileKind::Image,
        "audio" => FileKind::Audio,
        "video" => FileKind::Video,
        _ => FileKind::Document,
    }
}

/// Beschreibung der Fähigkeiten und Grenzen eines Anbieters.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderSpec {
    pub provider: Provider,
    pub display_name: String,
    pub env_var_name: String,
    pub supported_modes: Vec<ExecutionMode>,
    pub has_background: bool,
    pub batch_ready: bool,
    pub live_chat_ready: bool,
    pub supports_prompt_cache: bool,
    pub prompt_cache_modes: Vec<ExecutionMode>,
    pub prompt_cache_default_modes: Vec<ExecutionMode>,
    pub prompt_cache_label: Option<String>,
    pub prompt_cache_hint: Option<String>,
    pub prompt_cache_short_label: Option<String>,
    pub supports_code_execution: bool,
    pub code_execution_label: Option<String>,
    pub code_execution_hint: Option<String>,
    pub code_execution_cost_hint: Option<String>,
    pub max_output_tokens_batch: u32,
    pub max_output_tokens_background: Option<u32>,
    pub supported_file_kinds: Vec<FileKind>,
    pub excluded_extensions: Vec<String>,
    pub excluded_hint: Option<String>,
    pub files_hint: String,
    pub files_hint_code_execution: Option<String>,
    pub batch_window: String,
    pub costs_note: Option<String>,
}

/// Endungen, die Claude als Dokument-Block nicht direkt annimmt (analog `OFFICE_EXTENSIONS`).
pub const CLAUDE_OFFICE_EXTENSIONS: &[&str] =
    &[".docx", ".doc", ".odt", ".pptx", ".ppt", ".xlsx", ".xls"];

/// Endungen, die bei aktivierter Claude-Code-Ausführung über `container_upload`
/// in der Python-Sandbox ausgewertet werden (`pandas`, `openpyxl`, `xlrd`, `python-docx`, `python-pptx`).
pub const CLAUDE_CONTAINER_UPLOAD_EXTENSIONS: &[&str] = &[
    ".csv", ".tsv", ".xlsx", ".xls", ".json", ".xml", ".docx", ".pptx",
];

/// Office-Endungen aus [`CLAUDE_OFFICE_EXTENSIONS`], die bei Claude ausschließlich
/// bei aktivierter Code-Ausführung über `container_upload` zulässig sind.
pub const CLAUDE_CODE_EXECUTION_OFFICE_EXTENSIONS: &[&str] = &[".xlsx", ".xls", ".docx", ".pptx"];

fn gemini_spec() -> ProviderSpec {
    let provider = Provider::Gemini;
    ProviderSpec {
        provider,
        display_name: provider.display_name().to_string(),
        env_var_name: provider.env_var_name().to_string(),
        supported_modes: vec![
            ExecutionMode::Batch,
            ExecutionMode::Background,
            ExecutionMode::LiveChat,
        ],
        has_background: true,
        batch_ready: true,
        live_chat_ready: true,
        supports_prompt_cache: true,
        prompt_cache_modes: vec![ExecutionMode::Background, ExecutionMode::LiveChat],
        prompt_cache_default_modes: vec![ExecutionMode::LiveChat],
        prompt_cache_label: Some(
            "Implizites Prompt-Caching nutzen (ab 12.01.2027: Schreiben 1,25×, Lesen 0,05× Eingabepreis, mind. 5 Min. gültig)"
                .to_string(),
        ),
        prompt_cache_hint: Some(
            "Lohnt sich bei Mehrrunden-Chats und wiederholten Präfixen ab 4.096 Token. Aus = keine Cache-Schreibvorgänge (cache_control off); vorhandene Cache-Treffer werden weiter rabattiert. Batch-Jobs sind nicht betroffen und cachen weiterhin kostenlos."
                .to_string(),
        ),
        prompt_cache_short_label: Some("Cache (5 Min.)".to_string()),
        supports_code_execution: true,
        code_execution_label: Some(
            "Bilder erzeugen lassen (Code-Ausführung / Matplotlib)".to_string(),
        ),
        code_execution_hint: None,
        code_execution_cost_hint: None,
        max_output_tokens_batch: 32_768,
        max_output_tokens_background: Some(1_048_576),
        supported_file_kinds: vec![
            FileKind::Document,
            FileKind::Image,
            FileKind::Audio,
            FileKind::Video,
        ],
        excluded_extensions: vec![],
        excluded_hint: None,
        files_hint: "PDF, Office, Text, Bilder, Audio und Video.".to_string(),
        files_hint_code_execution: None,
        batch_window: "Ergebnis nach Minuten bis Stunden, spätestens nach 24 Stunden".to_string(),
        costs_note: Some(
            "Tool-Use-Token (Code-Ausführung) zählen zum vollen Eingabepreis. Ab 12.01.2027 werden Cache-Schreibvorgänge bei aktiviertem Prompt-Caching (nicht Batch) konservativ mit 1,25× Eingabepreis für alle ungecachten Eingabe-Token ab 4.096 Token geschätzt."
                .to_string(),
        ),
    }
}

fn openai_spec() -> ProviderSpec {
    let provider = Provider::OpenAi;
    ProviderSpec {
        provider,
        display_name: provider.display_name().to_string(),
        env_var_name: provider.env_var_name().to_string(),
        supported_modes: vec![ExecutionMode::Batch, ExecutionMode::LiveChat],
        has_background: false,
        batch_ready: false,
        live_chat_ready: true,
        supports_prompt_cache: false,
        prompt_cache_modes: vec![],
        prompt_cache_default_modes: vec![],
        prompt_cache_label: None,
        prompt_cache_hint: None,
        prompt_cache_short_label: None,
        supports_code_execution: false,
        code_execution_label: None,
        code_execution_hint: None,
        code_execution_cost_hint: None,
        max_output_tokens_batch: 128_000,
        max_output_tokens_background: None,
        supported_file_kinds: vec![FileKind::Document, FileKind::Image],
        excluded_extensions: vec![],
        excluded_hint: None,
        files_hint: "PDF, Office, Text und Bilder.".to_string(),
        files_hint_code_execution: None,
        batch_window: "Ergebnis nach Minuten bis Stunden, spätestens nach 24 Stunden".to_string(),
        costs_note: Some(
            "Das Schreiben in den Cache, das OpenAI gesondert berechnet, ist nicht eingerechnet."
                .to_string(),
        ),
    }
}

fn claude_spec() -> ProviderSpec {
    let provider = Provider::Claude;
    ProviderSpec {
        provider,
        display_name: provider.display_name().to_string(),
        env_var_name: provider.env_var_name().to_string(),
        supported_modes: vec![ExecutionMode::Batch, ExecutionMode::LiveChat],
        has_background: false,
        batch_ready: false,
        live_chat_ready: true,
        supports_prompt_cache: true,
        prompt_cache_modes: vec![ExecutionMode::Batch, ExecutionMode::LiveChat],
        prompt_cache_default_modes: vec![],
        prompt_cache_label: Some(
            "Dateien im Prompt-Cache halten (1 Stunde, Schreiben 2× Eingabepreis)".to_string(),
        ),
        prompt_cache_hint: None,
        prompt_cache_short_label: Some("Cache (1h)".to_string()),
        supports_code_execution: true,
        code_execution_label: Some(
            "Dateien erzeugen lassen (Code-Ausführung: PDF, Office, Diagramme)".to_string(),
        ),
        code_execution_hint: Some(
            "Hinweis: Nur Dateien direkt auf oberster Ebene in $OUTPUT_DIR erscheinen als Download-Artefakt (bei Bedarf im Prompt angeben)."
                .to_string(),
        ),
        code_execution_cost_hint: Some(
            "Kostenhinweis (Container-Upload): Angehängte Analysedateien (.csv, .tsv, .xlsx, .xls, .json, .xml, .docx, .pptx) werden vorab in die Sandbox geladen und lösen laut Anthropic Container-Abrechnung (mind. 5 Min., außerhalb des Freikontingents 0,05 USD/h) auch dann aus, wenn Claude das Code-Werkzeug im Turn nicht aufruft."
                .to_string(),
        ),
        max_output_tokens_batch: 128_000,
        max_output_tokens_background: None,
        supported_file_kinds: vec![FileKind::Document, FileKind::Image],
        excluded_extensions: CLAUDE_OFFICE_EXTENSIONS
            .iter()
            .map(|ext| (*ext).to_string())
            .collect(),
        excluded_hint: Some(
            "nur PDF, Text (auch CSV) und Bilder. Exportiere sie als PDF (Tabellen als CSV) oder nutze .docx/.pptx/.xlsx/.xls mit aktivierter Code-Ausführung."
                .to_string(),
        ),
        files_hint: "PDF, Text (auch CSV) und Bilder.".to_string(),
        files_hint_code_execution: Some(
            "PDF, Text, Bilder sowie Sandbox-Analysedateien (.csv, .tsv, .xlsx, .xls, .json, .xml, .docx, .pptx)."
                .to_string(),
        ),
        batch_window: "Ergebnis meist innerhalb einer Stunde, spätestens nach 24 Stunden"
            .to_string(),
        costs_note: Some(
            "Cache-Schreiben ist eingerechnet (1h: 2×, 5m: 1,25×). Sandbox-Containerzeit (auch bei vorab geladenen Analysedateien ohne Tool-Aufruf) steht nicht in der Schätzung."
                .to_string(),
        ),
    }
}

/// Liefert die statische Beschreibung eines Anbieters.
pub fn provider_spec(provider: Provider) -> ProviderSpec {
    match provider {
        Provider::Gemini => gemini_spec(),
        Provider::OpenAi => openai_spec(),
        Provider::Claude => claude_spec(),
    }
}

impl ProviderSpec {
    /// Gibt an, ob die Prompt-Cache-Option in der gewählten Betriebsart verfügbar ist.
    pub fn prompt_cache_applies(&self, mode: ExecutionMode) -> bool {
        self.supports_prompt_cache && self.prompt_cache_modes.contains(&mode)
    }

    /// Gibt den Standardwert der Prompt-Cache-Option in der gewählten Betriebsart zurück.
    pub fn prompt_cache_default(&self, mode: ExecutionMode) -> bool {
        self.prompt_cache_applies(mode) && self.prompt_cache_default_modes.contains(&mode)
    }
}

/// Alle Anbieterbeschreibungen in Reihenfolge der Seitenleiste.
pub fn provider_specs() -> Vec<ProviderSpec> {
    Provider::ALL.into_iter().map(provider_spec).collect()
}

const FILE_TYPES: &[(&str, FileKind, &str)] = &[
    (".pdf", FileKind::Document, "application/pdf"),
    (
        ".docx",
        FileKind::Document,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    (".doc", FileKind::Document, "application/msword"),
    (
        ".odt",
        FileKind::Document,
        "application/vnd.oasis.opendocument.text",
    ),
    (
        ".pptx",
        FileKind::Document,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    (".ppt", FileKind::Document, "application/vnd.ms-powerpoint"),
    (
        ".xlsx",
        FileKind::Document,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    (".xls", FileKind::Document, "application/vnd.ms-excel"),
    (".csv", FileKind::Document, "text/csv"),
    (".txt", FileKind::Document, "text/plain"),
    (".text", FileKind::Document, "text/plain"),
    (".md", FileKind::Document, "text/plain"),
    (".markdown", FileKind::Document, "text/plain"),
    (".rst", FileKind::Document, "text/plain"),
    (".log", FileKind::Document, "text/plain"),
    (".json", FileKind::Document, "text/plain"),
    (".html", FileKind::Document, "text/plain"),
    (".htm", FileKind::Document, "text/plain"),
    (".xml", FileKind::Document, "text/plain"),
    (".css", FileKind::Document, "text/plain"),
    (".js", FileKind::Document, "text/plain"),
    (".py", FileKind::Document, "text/plain"),
    (".sql", FileKind::Document, "text/plain"),
    (".c", FileKind::Document, "text/plain"),
    (".cpp", FileKind::Document, "text/plain"),
    (".h", FileKind::Document, "text/plain"),
    (".tsv", FileKind::Document, "text/plain"),
    (".srt", FileKind::Document, "text/plain"),
    (".vtt", FileKind::Document, "text/plain"),
    (".png", FileKind::Image, "image/png"),
    (".jpg", FileKind::Image, "image/jpeg"),
    (".jpeg", FileKind::Image, "image/jpeg"),
    (".webp", FileKind::Image, "image/webp"),
    (".mp3", FileKind::Audio, "audio/mp3"),
    (".wav", FileKind::Audio, "audio/wav"),
    (".m4a", FileKind::Audio, "audio/m4a"),
    (".aac", FileKind::Audio, "audio/aac"),
    (".ogg", FileKind::Audio, "audio/ogg"),
    (".flac", FileKind::Audio, "audio/flac"),
    (".aiff", FileKind::Audio, "audio/aiff"),
    (".mp4", FileKind::Video, "video/mp4"),
    (".mov", FileKind::Video, "video/mov"),
    (".avi", FileKind::Video, "video/avi"),
    (".webm", FileKind::Video, "video/webm"),
    (".wmv", FileKind::Video, "video/wmv"),
    (".mpeg", FileKind::Video, "video/mpeg"),
    (".mpg", FileKind::Video, "video/mpeg"),
    (".3gp", FileKind::Video, "video/3gpp"),
];

fn file_extension(filename: &str) -> String {
    Path::new(filename)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!(".{}", s.to_ascii_lowercase()))
        .unwrap_or_default()
}

/// `true`, wenn der Dateiname bei aktivierter Claude-Code-Ausführung über `container_upload`
/// in die Sandbox geladen werden soll.
pub fn is_claude_container_upload_file(filename: &str) -> bool {
    let ext = file_extension(filename);
    CLAUDE_CONTAINER_UPLOAD_EXTENSIONS.contains(&ext.as_str())
}

/// `true`, wenn der Dateiname bei Claude ausschließlich mit aktivierter Code-Ausführung
/// über `container_upload` zulässig ist (`.xlsx`, `.xls`, `.docx`, `.pptx`).
pub fn is_claude_code_execution_only_file(filename: &str) -> bool {
    let ext = file_extension(filename);
    CLAUDE_CODE_EXECUTION_OFFICE_EXTENSIONS.contains(&ext.as_str())
}

/// Dateiendung -> (Art, MIME-Typ) exakt nach `ai-batch-ui/src/aibui/files.py`.
pub fn classify_file(filename: &str) -> Result<(FileKind, &'static str), CoreError> {
    let ext = file_extension(filename);

    if ext.is_empty() {
        return Err(CoreError::Validation(format!(
            "„{filename}“: Ohne Endung lässt sich der Dateityp nicht erkennen."
        )));
    }

    FILE_TYPES
        .iter()
        .find(|(known, _, _)| *known == ext.as_str())
        .map(|(_, kind, mime)| (*kind, *mime))
        .ok_or_else(|| {
            CoreError::Validation(format!(
                "„{filename}“: Der Dateityp {ext} wird nicht unterstützt."
            ))
        })
}

fn validate_unsupported_kind(provider: Provider, name: &str, kind: FileKind) -> String {
    let accepted = Provider::ALL
        .into_iter()
        .filter(|p| provider_spec(*p).supported_file_kinds.contains(&kind))
        .map(Provider::display_name)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "„{name}“: {} nimmt {} nicht an, nur {accepted}.",
        provider.display_name(),
        kind.label_de()
    )
}

fn validate_excluded_extension(
    spec: &ProviderSpec,
    name: &str,
    ext: &str,
    enable_code_execution: bool,
) -> Option<String> {
    if !spec.excluded_extensions.contains(&ext.to_string()) {
        return None;
    }
    let is_code_exec_office =
        spec.provider == Provider::Claude && CLAUDE_CODE_EXECUTION_OFFICE_EXTENSIONS.contains(&ext);
    if is_code_exec_office {
        return (!enable_code_execution).then(|| {
            format!(
                "„{name}“: {ext}-Dateien nimmt Claude ohne Code-Ausführung nicht an. Aktiviere „Dateien erzeugen lassen (Code-Ausführung)“ für die Sandbox-Auswertung oder exportiere als PDF bzw. CSV."
            )
        });
    }
    let hint = spec
        .excluded_hint
        .as_deref()
        .unwrap_or("dieser Dateityp wird vom Anbieter abgelehnt.");
    Some(format!(
        "„{name}“: {ext}-Dateien nimmt {} nicht an, {hint}",
        spec.provider.display_name()
    ))
}

fn validate_single_file(
    spec: &ProviderSpec,
    name: &str,
    enable_code_execution: bool,
) -> Option<String> {
    let (kind, _mime) = match classify_file(name) {
        Ok(info) => info,
        Err(err) => return Some(err.to_string()),
    };
    if !spec.supported_file_kinds.contains(&kind) {
        return Some(validate_unsupported_kind(spec.provider, name, kind));
    }
    let ext = file_extension(name);
    validate_excluded_extension(spec, name, &ext, enable_code_execution)
}

/// Prüft eine Liste von Dateinamen für den gewählten Anbieter (ohne aktivierte Code-Ausführung).
///
/// Gibt eine Liste verständlicher deutscher Fehlermeldungen zurück (leer = alles zulässig).
pub fn validate_files_for_provider(provider: Provider, filenames: &[String]) -> Vec<String> {
    validate_files_for_provider_with_options(provider, filenames, false)
}

/// Prüft eine Liste von Dateinamen für den gewählten Anbieter unter Berücksichtigung
/// von `enable_code_execution` (erlaubt bei Claude `.xlsx`/`.xls`/`.docx`/`.pptx` in der Sandbox).
pub fn validate_files_for_provider_with_options(
    provider: Provider,
    filenames: &[String],
    enable_code_execution: bool,
) -> Vec<String> {
    let spec = provider_spec(provider);
    filenames
        .iter()
        .filter_map(|name| validate_single_file(&spec, name, enable_code_execution))
        .collect()
}

/// Referenz auf eine beim Anbieter hochgeladene Eingabedatei.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadedFile {
    pub id: String,
    pub original_name: String,
    pub mime_type: String,
    pub sha256: String,
}

/// Parameter zum Starten eines Batch- oder Hintergrund-Laufs.
///
/// Wichtig: Implementierungen müssen die Anfrage immer in stabiler Prefix-Reihenfolge
/// `[system] [files in fester Reihenfolge] [prompt]` aufbauen, um Prompt-Caching zu erhalten.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchStartRequest {
    pub label: String,
    pub model: String,
    pub mode: ExecutionMode,
    pub system: String,
    pub files: Vec<UploadedFile>,
    pub prompts: Vec<String>,
    pub thinking_effort: Option<String>,
    pub max_output_tokens: u32,
    pub enable_prompt_cache: bool,
    pub enable_code_execution: bool,
}

/// Kennung eines laufenden Batch- oder Hintergrund-Jobs beim Anbieter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchJobHandle {
    pub job_name: String,
    #[serde(default)]
    pub mode: ExecutionMode,
    pub interactions: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    pub prompts: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub known_rows: Vec<JobRow>,
}

impl BatchJobHandle {
    /// Erzeugt ein Handle für einen klassischen Batch-Job.
    pub fn batch(
        job_name: impl Into<String>,
        prompts: std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self {
            job_name: job_name.into(),
            mode: ExecutionMode::Batch,
            interactions: None,
            prompts,
            known_rows: Vec::new(),
        }
    }

    /// Erzeugt ein Handle für einen Hintergrund-Lauf (Interactions API).
    pub fn background(
        job_name: impl Into<String>,
        interactions: std::collections::BTreeMap<String, String>,
        prompts: std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self {
            job_name: job_name.into(),
            mode: ExecutionMode::Background,
            interactions: Some(interactions),
            prompts,
            known_rows: Vec::new(),
        }
    }

    /// Ergänzt bereits beendete Ergebniszeilen früherer Abfragen (vermeidet erneutes Laden).
    pub fn with_known_rows(mut self, rows: Vec<JobRow>) -> Self {
        self.known_rows = rows;
        self
    }

    /// Baut ein Polling-/Abbruch-Handle aus einem gespeicherten [`JobEntry`].
    pub fn from_job_entry(entry: &JobEntry) -> Self {
        Self {
            job_name: entry.name.clone(),
            mode: entry.mode,
            interactions: entry.interactions.clone(),
            prompts: entry.prompts.clone(),
            known_rows: entry.rows.clone(),
        }
    }

    /// `true`, wenn das Handle zu einem Hintergrund-Lauf statt eines Batches gehört.
    pub fn is_background(&self) -> bool {
        self.mode == ExecutionMode::Background || self.interactions.is_some()
    }
}

/// Ergebnis einer einzelnen Statusabfrage beim Anbieter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchPollResult {
    pub status: JobStatus,
    pub provider_state: String,
    pub rows: Option<Vec<JobRow>>,
    pub error: Option<serde_json::Value>,
    pub api_model: Option<String>,
}

/// Einheitliche Schnittstelle für asynchrone Batch- und Hintergrund-APIs (ab M2).
#[async_trait]
pub trait BatchProvider: Send + Sync {
    fn provider(&self) -> Provider;

    async fn upload_file(
        &self,
        filename: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<UploadedFile, CoreError>;

    async fn start_batch(&self, request: BatchStartRequest) -> Result<BatchJobHandle, CoreError>;

    async fn poll_batch(&self, handle: &BatchJobHandle) -> Result<BatchPollResult, CoreError>;

    async fn cancel_batch(&self, handle: &BatchJobHandle) -> Result<(), CoreError>;
}

/// Rolle einer Nachricht im interaktiven Live-Chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveChatRole {
    User,
    Assistant,
}

/// Einzelne Textnachricht im Multi-Turn-Live-Chat-Verlauf.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveChatMessage {
    pub role: LiveChatRole,
    pub text: String,
    /// Gespeicherte Antwortschritte einer Assistant-Nachricht (nur Gemini Interactions API);
    /// leer bedeutet: die Antwort wird als reiner Text wiederholt.
    #[serde(default)]
    pub replay_steps: Vec<serde_json::Value>,
}

/// Anfrage für einen interaktiven Live-Chat-Zug (Meilenstein M4).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveChatRequest {
    pub model: String,
    pub system: String,
    pub files: Vec<UploadedFile>,
    pub messages: Vec<LiveChatMessage>,
    pub thinking_effort: Option<String>,
    pub max_output_tokens: u32,
    #[serde(default)]
    pub enable_prompt_cache: bool,
    #[serde(default)]
    pub enable_code_execution: bool,
    #[serde(default)]
    pub artifact_entry: Option<String>,
    #[serde(default)]
    pub artifact_row_key: Option<String>,
    #[serde(default)]
    pub container_id: Option<String>,
}

/// Stream-Ereignis während einer Live-Chat-Antwort (M4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LiveChatStreamEvent {
    Progress { step: String },
    ThinkingDelta { text: String },
    TextDelta { text: String },
    ContainerUpdated { container_id: Option<String> },
    Completed { row: Box<JobRow> },
    Failed { message: String },
}

/// Schnittstelle für direkten Streaming-Chat (Meilenstein M4).
#[async_trait]
pub trait LiveChatProvider: Send + Sync {
    fn provider(&self) -> Provider;

    async fn upload_file(
        &self,
        filename: &str,
        bytes: &[u8],
        mime_type: &str,
    ) -> Result<UploadedFile, CoreError>;

    async fn send_message_stream(
        &self,
        request: LiveChatRequest,
        events: UnboundedSender<LiveChatStreamEvent>,
    ) -> Result<(), CoreError>;

    /// Lädt eine einzelne erzeugte Datei gezielt nach (standardmäßig nur für Claude unterstützt).
    async fn download_artifact(
        &self,
        _entry_name: &str,
        _row_key: &str,
        _file_id: &str,
    ) -> Result<RowFile, CoreError> {
        Err(CoreError::Validation(format!(
            "Gezieltes Nachladen einzelner Artefakte wird für {} nicht unterstützt.",
            self.provider().display_name()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_extensions_case_insensitively() {
        let (kind, mime) = classify_file("Bericht.PDF").expect("PDF muss erkannt werden");
        assert_eq!(kind, FileKind::Document);
        assert_eq!(mime, "application/pdf");

        let (kind, mime) = classify_file("diagramm.png").expect("PNG muss erkannt werden");
        assert_eq!(kind, FileKind::Image);
        assert_eq!(mime, "image/png");

        let (kind, mime) = classify_file("notizen.MD").expect("MD muss erkannt werden");
        assert_eq!(kind, FileKind::Document);
        assert_eq!(mime, "text/plain");
    }

    #[test]
    fn rejects_unknown_and_missing_extensions() {
        assert!(classify_file("ohne_endung").is_err());
        assert!(classify_file("archiv.zip").is_err());
    }

    #[test]
    fn validates_provider_specific_file_limits() {
        let files = vec![
            "bericht.pdf".to_string(),
            "tabelle.xlsx".to_string(),
            "audio.mp3".to_string(),
        ];

        assert!(validate_files_for_provider(Provider::Gemini, &files).is_empty());

        let openai_problems = validate_files_for_provider(Provider::OpenAi, &files);
        assert_eq!(openai_problems.len(), 1);
        assert!(openai_problems[0].contains("audio.mp3"));

        let claude_problems = validate_files_for_provider(Provider::Claude, &files);
        assert_eq!(claude_problems.len(), 2);
        assert!(claude_problems[0].contains("tabelle.xlsx"));
        assert!(claude_problems[1].contains("audio.mp3"));
    }

    #[test]
    fn provider_from_name_ci_accepts_aliases() {
        assert_eq!(Provider::from_name_ci("Gemini"), Some(Provider::Gemini));
        assert_eq!(Provider::from_name_ci("google"), Some(Provider::Gemini));
        assert_eq!(Provider::from_name_ci("OPENAI"), Some(Provider::OpenAi));
        assert_eq!(Provider::from_name_ci("Anthropic"), Some(Provider::Claude));
        assert_eq!(Provider::from_name_ci("lokal"), None);
    }

    #[test]
    fn only_claude_exposes_output_dir_code_execution_hint() {
        let claude = provider_spec(Provider::Claude);
        let claude_hint = claude
            .code_execution_hint
            .expect("Claude benötigt den $OUTPUT_DIR-Hinweis");
        assert!(claude_hint.contains("$OUTPUT_DIR"));
        let cost_hint = claude
            .code_execution_cost_hint
            .expect("Claude benötigt den Container-Kostenhinweis");
        assert!(cost_hint.contains("0,05 USD/h"));
        assert!(cost_hint.contains("nicht aufruft"));
        assert!(
            claude
                .files_hint_code_execution
                .as_deref()
                .is_some_and(|h| h.contains(".xlsx") && h.contains(".docx") && h.contains(".pptx"))
        );
        assert!(
            claude
                .costs_note
                .as_deref()
                .is_some_and(|n| n.contains("Containerzeit"))
        );

        for other in [Provider::Gemini, Provider::OpenAi] {
            let spec = provider_spec(other);
            assert!(spec.code_execution_hint.is_none());
            assert!(spec.code_execution_cost_hint.is_none());
            assert!(spec.files_hint_code_execution.is_none());
        }
    }

    #[test]
    fn claude_validation_handles_container_upload_and_modern_office_by_flag() {
        let modern_and_data = vec![
            "daten.csv".to_string(),
            "werte.tsv".to_string(),
            "umsatz.xlsx".to_string(),
            "alt.xls".to_string(),
            "payload.json".to_string(),
            "schema.xml".to_string(),
            "bericht.docx".to_string(),
            "folien.pptx".to_string(),
            "dok.pdf".to_string(),
            "grafik.png".to_string(),
        ];

        assert!(
            validate_files_for_provider_with_options(Provider::Claude, &modern_and_data, true)
                .is_empty()
        );

        let without_code =
            validate_files_for_provider_with_options(Provider::Claude, &modern_and_data, false);
        assert_eq!(without_code.len(), 4);
        assert!(
            without_code
                .iter()
                .all(|msg| msg.contains("Code-Ausführung"))
        );
        assert!(without_code[0].contains("umsatz.xlsx"));
        assert!(without_code[1].contains("alt.xls"));
        assert!(without_code[2].contains("bericht.docx"));
        assert!(without_code[3].contains("folien.pptx"));

        let legacy_office = vec![
            "alt.doc".to_string(),
            "alt.odt".to_string(),
            "alt.ppt".to_string(),
            "ton.mp3".to_string(),
        ];
        assert_eq!(
            validate_files_for_provider_with_options(Provider::Claude, &legacy_office, true).len(),
            4
        );
        assert_eq!(
            validate_files_for_provider_with_options(Provider::Claude, &legacy_office, false).len(),
            4
        );
    }

    #[test]
    fn classifies_claude_container_upload_and_code_execution_only_extensions() {
        for name in [
            "a.csv", "B.TSV", "c.xlsx", "D.XLS", "e.json", "f.xml", "g.DOCX", "h.pptx",
        ] {
            assert!(is_claude_container_upload_file(name), "erwartet: {name}");
        }
        for name in [
            "a.pdf", "b.png", "c.txt", "d.md", "e.py", "f.doc", "g.odt", "ohne",
        ] {
            assert!(!is_claude_container_upload_file(name), "unerwartet: {name}");
        }
        for name in ["a.xlsx", "b.xls", "c.docx", "d.pptx"] {
            assert!(is_claude_code_execution_only_file(name));
        }
        for name in ["a.csv", "b.json", "c.pdf", "d.doc", "e.ppt", "f.odt"] {
            assert!(!is_claude_code_execution_only_file(name));
        }
    }

    #[test]
    fn gemini_prompt_cache_modes_and_texts_match_jan_2027_rules() {
        let gemini = provider_spec(Provider::Gemini);
        assert!(!gemini.prompt_cache_applies(ExecutionMode::Batch));
        assert!(gemini.prompt_cache_applies(ExecutionMode::Background));
        assert!(gemini.prompt_cache_applies(ExecutionMode::LiveChat));
        assert!(!gemini.prompt_cache_default(ExecutionMode::Batch));
        assert!(!gemini.prompt_cache_default(ExecutionMode::Background));
        assert!(gemini.prompt_cache_default(ExecutionMode::LiveChat));
        assert_eq!(
            gemini.prompt_cache_short_label.as_deref(),
            Some("Cache (5 Min.)")
        );
        for text in [
            gemini.prompt_cache_label.as_deref(),
            gemini.costs_note.as_deref(),
        ] {
            assert!(text.is_some_and(|s| s.contains("12.01.2027") && s.contains("1,25×")));
        }
        assert!(
            gemini
                .prompt_cache_hint
                .as_deref()
                .is_some_and(|s| s.contains("4.096") && s.contains("Batch-Jobs"))
        );
    }

    #[test]
    fn claude_and_openai_prompt_cache_rules_stay_unchanged() {
        let claude = provider_spec(Provider::Claude);
        assert!(claude.prompt_cache_applies(ExecutionMode::Batch));
        assert!(claude.prompt_cache_applies(ExecutionMode::LiveChat));
        assert!(!claude.prompt_cache_default(ExecutionMode::Batch));
        assert!(!claude.prompt_cache_default(ExecutionMode::LiveChat));
        assert_eq!(
            claude.prompt_cache_short_label.as_deref(),
            Some("Cache (1h)")
        );
        assert!(claude.prompt_cache_hint.is_none());

        let openai = provider_spec(Provider::OpenAi);
        for mode in [
            ExecutionMode::Batch,
            ExecutionMode::Background,
            ExecutionMode::LiveChat,
        ] {
            assert!(!openai.prompt_cache_applies(mode));
            assert!(!openai.prompt_cache_default(mode));
        }
    }
}
