# AI Batch Rusty UI

Native Ubuntu-26.04-Desktop-Anwendung (Wayland) in **Rust (Tauri v2 + Svelte 5)** für asynchrone **AI Batch APIs** (Gemini, OpenAI, Claude) – Nachfolger von [longliveenduro/ai-batch-ui](https://github.com/longliveenduro/ai-batch-ui) (siehe [Issue #143](https://github.com/longliveenduro/ai-batch-ui/issues/143)).

## Ziele

- **Einzelnes Desktop-Paket (`.deb`)** für Ubuntu 26.04 (Wayland) – kein separat startendes Front- und Backend, keine Python-Runtime nötig.
- **Online-APIs der großen Anbieter:** Google Gemini (Batch & Hintergrund / Long Decode), OpenAI (Batch) und Anthropic Claude (Message Batches). Keine lokalen Modelle.
- **Weboberflächen-Komfort für LLM-Antworten:** GFM-Markdown, Syntax-Highlighting, Code-Boxen mit **Kopieren**-Button, **Klartext-Kopie**, **Mermaid-Diagramme** (offline, Quelltext-Fallback), **KaTeX-Formeln** (währungssicher), vollständiger **Markdown-Export** mit sicherem `file_stem`, Inline-Bildvorschau (PNG/JPG/WEBP/GIF/SVG), **PDF-Schnellansicht** (`pdfjs-dist`, lokaler Worker) und Artefakt-Karten (Office-Dokumente) zum Speichern und Öffnen per System-App (`xdg-open`).
- **Hintergrund-Verarbeitung ohne Tab-Abbruch:** Persistentes `tokio`-Polling in der Rust-Schicht ersetzt den Streamlit-Rerun-Zyklus.
- **Zukunftssicher für Live-Chat & Drive:** Optionaler **Live-/Streaming-Chat** (M4) ist für Gemini, OpenAI und Claude umgesetzt (`LiveChatProvider` & SSE); Google-Drive-Integration folgt separat (M5).
- **Nahtlose Migration aus `ai-batch-ui`:** Direkte Unterstützung von `conf/prices.toml` und Import bestehender `data/batch_jobs.json`-Verläufe in die lokale SQLite-Datenbank; API-Keys werden sicher im Ubuntu-Schlüsselbund (Secret Service / GNOME Keyring) gespeichert.

## Aktueller Stand (Meilenstein M4 – Live-/Streaming-Chat umgesetzt)

Bereits umgesetzt:

- **Architektur-Evaluierung & ADR:** [`docs/architecture.md`](docs/architecture.md)
- **Entwicklerhandbuch:** [`docs/development.md`](docs/development.md)
- **Rust-Fachlogik (`crates/aibui-core`):** Modelle, Preise (Stand 18.12.2026), `prices.toml`-Parser, Kostenschätzung, Dateityp-Validierung, `BatchProvider`- & `LiveChatProvider`-Traits, SQLite-Persistenz (Schema v4 inkl. `file_upload_cache`, `file_paths_json` und `job_rows.thinking`), Legacy-Import (`batch_jobs.json`), Keyring-Speicher mit Env-Fallback, HTTP-Schicht (`reqwest`, Timeouts inkl. Streaming-Preset, IPv4-first-DNS), Secret-maskierendes `tracing`-Logging, Artefakt-Ablage inkl. Typ-/MIME-Klassifikation und sicherem Lesen/Kopieren, vollständiger Markdown-Export (`export.rs`), Auto-Naming-Logik, Gesprächsverlauf (`talk.rs`), Google-Gemini-Provider (Batch & Hintergrund/Long Decode) sowie **Live-/Streaming-Chat-Provider (`live_chat/`) für Gemini, OpenAI und Claude** (SSE-Streaming, Files-API-Upload mit SHA-256-Cache, `LiveChatRunner` mit Abbruch & Batch-Poller-Isolation).
- **Hintergrund-Orchestrierung & Desktop-App (`crates/aibui-core/src/jobs/`, `apps/desktop`):** Asynchroner Job-Start per Tauri-Command, persistente `tokio`-Polling-Schleife (10-Sekunden-Takt, Stopp nach 3 Fehlern in Folge bzw. sofort bei HTTP 403/404, Wiederaufnahme laufender Jobs nach App-Neustart), Live-Updates über Tauri-Events (`job-event`) unabhängig vom aktiven Tab, nativer Datei-Dialog via `tauri-plugin-dialog` (XDG Desktop Portal) sowie Verlaufsaktionen (*Abbrechen*, *Löschen* inkl. Artefakte, *Eingaben übernehmen*, *Gespräch fortsetzen*).
- **Tests & CI (`.github/workflows/ci.yml`):** Offline-Tests für `aibui-core`, Frontend (Vitest + `@testing-library/svelte` in `apps/desktop/`), Tauri-IPC (`tauri::test` in `apps/desktop/src-tauri/tests/ipc_commands.rs`), automatische Tauri-v2-Versionsparitätsprüfung (`npm run check:tauri-parity` zwischen `Cargo.lock` und `apps/desktop/package-lock.json`), `cargo-deny`-Prüfung (`deny.toml` für RustSec-Advisories inkl. `yanked`/`unmaintained`/`unsound`, Lizenzen, Bans & Quellen), ESLint- und Durchschnitts-/Modul-Komplexitätsprüfung (`npm run lint` inkl. `complexity-report.mjs --check`, sowie `npm run lint:report` in der Job-Summary), `svelte-check`, Vite-Build und den vollständigen Tauri-v2-Workspace auf Linux.
- **Abhängigkeits-Updates & Sicherheit (`.github/dependabot.yml`):** Wöchentliche Dependabot-Updates für den Cargo-Workspace (`/`), das Frontend (`npm` in `/apps/desktop`) und GitHub Actions (`/`) mit 7-Tage-Cooldown, Minor-/Patch-Gruppierung (Major einzeln), separaten Tauri-Gruppen (`tauri-rust` / `tauri-frontend`) sowie aktivierten Dependabot Alerts & Security Updates.

> **Hinweis:** Über die generische `DefaultProviderFactory` ist im **Batch-/Hintergrund-Modus** aktuell **Google Gemini** freigeschaltet; **OpenAI** (#4) und **Claude** (#5) folgen in eigenen PRs und zeigen bis dahin eine klare Meldung in der Oberfläche. Im neuen **Live-Chat-Tab (M4, #8)** stehen alle drei Anbieter (**Gemini, OpenAI, Claude**) mit SSE-Streaming, Dateianhängen (Files API + SHA-256-Cache), ein-/ausklappbarem Denkprozess, zuverlässigem Stream-Abbruch, SQLite-Persistenz und „Aus Batch-Antwort Live-Chat starten“ bereit. Auto-Naming-UI (inkl. Persistenz im WebView-`localStorage`), Titel-/Beschreibungsbearbeitung, erweiterte Verlaufssuche (#14), Zeilenfehler, Abschluss-Warnungen (`finish_notice`), Kostenaufschlüsselung inkl. Betriebsart-Vergleich und Lauf-Metadaten (#23), **Rich-LLM-Rendering (Mermaid, KaTeX, Klartext-Kopie), Markdown-Export mit `JobEntryDto::file_stem` und Artefakt-Vorschau/-Verwaltung** (#7, #21) sowie **gesendete Anfrage im Detail, kopierbarer Verlaufstext und aufklappbare Roh-Usage-Ansicht (`usage.raw`)** (#26) sind umgesetzt.

## Projektstruktur

```text
ai-batch-rusty-ui/
├── Cargo.toml                  # Cargo-Workspace (default-members, [workspace.package/.dependencies])
├── deny.toml                   # cargo-deny-Regeln (Advisories, Lizenzen, Bans, Quellen)
├── crates/
│   └── aibui-core/             # 100 % Rust, GUI-frei, offline testbar
│       └── src/
│           ├── error.rs        # CoreError (deutsche Fehlermeldungen)
│           ├── logging.rs      # tracing-Logging mit Secret-Maskierung & Rotation
│           ├── http.rs         # reqwest-Client (Timeouts, IPv4-first-DNS)
│           ├── file_cache.rs   # SHA-256-Datei-Upload-Cache mit TTL-Prüfung
│           ├── artifacts.rs    # Atomare Artefakt-Ablage, MIME/Typ, sicheres Lesen/Kopieren
│           ├── export.rs       # Vollständiger Markdown-Export inkl. Token- & Kostenübersicht
│           ├── naming.rs       # Auto-Naming & Gesprächsverlauf-Erkennung
│           ├── talk.rs         # Gesprächsverlauf-Formatierung („Gespräch fortsetzen“)
│           ├── jobs/           # JobRunner, Polling-Policy, Factory, Events, Reuse
│           ├── live_chat/      # LiveChatRunner, SSE-Parser, Gemini/OpenAI/Claude-Streaming, Seed
│           ├── gemini/         # Gemini-Provider (Batch, Hintergrund/Long Decode, Files, Bilder)
│           ├── provider.rs     # Provider, ExecutionMode, Dateiprüfung, Async-Traits
│           ├── models.rs       # Modelltabelle (Stand 18.12.2026)
│           ├── pricefile.rs    # Parser für conf/prices.toml
│           ├── pricing.rs      # Preisbuch, Kostenschätzung & Infobox-Daten
│           ├── records.rs      # JobEntry, JobRow, RowFile, TokenUsage
│           ├── legacy_import.rs# Toleranter Import für batch_jobs.json
│           ├── storage.rs      # XDG-Pfade & SQLite-JobStore (rusqlite bundled)
│           └── secrets.rs      # SecretStore (GNOME Keyring + Env-Fallback)
├── apps/
│   └── desktop/                # Tauri v2 + Svelte 5 Desktop-App
│       ├── src/                # App.svelte-Shell + modulare lib/-Komponenten
│       │   └── lib/            # Sidebar, NewJobForm, NewJobOptions, JobList, JobDetail, JobMetaBar,
│       │                       # JobDetailsEditor, JobRequestDetails, JobCostSummary, JobRowCard,
│       │                       # VerbatimTextBox, SettingsPanel, FilePicker, MarkdownView,
│       │                       # ArtifactCard, PdfQuickView, api, artifacts, clipboard, markdown,
│       │                       # math, mermaid, pdfPreview, plaintext, jobState, talk, demo,
│       │                       # format, naming, status
│       ├── eslint.config.js    # ESLint 9 + eslint-plugin-svelte + Komplexitätsgrenzen
│       ├── scripts/            # complexity-report.mjs & check-tauri-parity.mjs
│       └── src-tauri/          # Tauri-v2-Host, Commands, Wayland-Quirk, .deb-Config
├── docs/
│   ├── architecture.md         # Evaluierung, ADR-001, Rust-Kompass & Roadmap
│   └── development.md          # Ubuntu-Setup, Workflow, Tests & CI
└── .github/
    ├── dependabot.yml          # Wöchentliche Updates (Cargo, npm, GitHub Actions)
    └── workflows/ci.yml        # GitHub Actions CI
```

## Schnellstart

### 1. Fachlogik (`aibui-core`) prüfen & testen

Benötigt lediglich eine aktuelle Rust-Toolchain (`rustup update stable`, empfohlen ≥ 1.89):

```bash
cargo test
cargo clippy -p aibui-core --all-targets -- -D warnings
```

Durch `default-members = ["crates/aibui-core"]` im Workspace-`Cargo.toml` läuft `cargo test` auch ohne installierte GTK-/WebKit-Header.

### 2. Frontend entwickeln (Browser-Vorschau mit Mock-Fallback)

Benötigt Node.js ≥ 22 (empfohlen: 24 LTS):

```bash
cd apps/desktop
npm install
npm run lint
npm run check
npm test
npm run dev
```

Im reinen Browser-Modus nutzt `src/lib/api.ts` einen typsicheren Mock-Fallback, damit UI-Arbeit auch ohne laufende WebKitGTK-Shell möglich ist.

### 3. Vollständige Desktop-App & `.deb`-Paket bauen (Ubuntu 26.04)

Zuerst die einmaligen System-Entwicklungspakete installieren (Details siehe [`docs/development.md`](docs/development.md)):

```bash
sudo apt install \
  build-essential pkg-config libssl-dev patchelf \
  libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev \
  libjavascriptcoregtk-4.1-dev librsvg2-dev libayatana-appindicator3-dev
```

Danach Entwicklung oder `.deb`-Paket:

```bash
cd apps/desktop
npm run tauri dev                  # Desktop-Fenster im Dev-Modus
npm run tauri build -- --bundles deb   # Erzeugt das einzelne .deb-Paket
```

## Verifikationsstand und Quellen

Die reguläre Testsuite und die CI laufen zu 100 % offline gegen Fakes und einen lokalen TCP-Mock-Server (`cargo test`). Sie bestätigen die Logik, nicht das Verhalten der echten Dienste.

**Gegen die echte Google-Gemini-API geprüft (20.12.2026, via `crates/aibui-core/tests/gemini_live.rs` mit `#[ignore]`, Key aus dem Ubuntu-Schlüsselbund):**

- **Files API:** Resumable Upload einer Textdatei (`3,88 s` → `ACTIVE`, Ablaufzeitpunkt `+48 h`) und SHA-256-Cache-Wiederverwendung unter anderem Dateinamen inkl. Remote-`ACTIVE`-Prüfung (`417,6 ms`, identische File-URI).
- **Batch API (`gemini-helium`, `code_execution`):** Minimaler Batch (`batches/2oix16cnt9kyz93hk99ctx9ueqpz1mdog6fh`, `JOB_STATE_RUNNING` → `JOB_STATE_SUCCEEDED` nach `174,3 s`), `responsesFile`-Download über `/download/v1beta/files/{id}:download?alt=media`, Parsing von `toolUsePromptTokenCount` (`tool=2773`, `in=283`, `out=133`) sowie lokale Speicherung eines gültigen PNG-Artefakts (`12.445 B`, PNG-Signatur geprüft, kein Base64 in `JobRow`).
- **Hintergrund-Modus / Interactions API (`gemini-helium`):** Kurze Interaktion (`in_progress` nach `4,1 s` → `completed` nach `10,3 s`, `finish=STOP`, `api_model="gemini-helium"`, `usage=(in=67, out=10)`, Text `"Sechs mal sieben ist 42."`) sowie Abbruch über `POST /v1beta/interactions/{id}/cancel` (`cancelled` nach `671 ms`, `finish=CANCELLED`).
- **Auto-Naming (`gemini-3.5-flash-lite`, `medium`):** `generate_job_name` (`2,19 s`, Titel `"TCP und UDP einfach erklärt"`) und `choose_job_label` (`generated=true`, ohne Warnung).
- **Beobachtete Abweichungen im Wire-Format:** keine. Zusätzlich deckt `mask_secrets` in `crates/aibui-core/src/logging.rs` nun auch Gemini-Keys im neueren `AQ.…`-Format ab.

**Weiterhin nur simuliert geprüft:** Long Decode über 65.536 Ausgabe-Token, Live-Chat-SSE-Streams gegen echte APIs (Gemini/OpenAI/Claude), OpenAI Batch (#4), Claude Batch (#5), Google Drive (#9) und die Kostenschätzung.

Quellen: [Gemini Batch](https://ai.google.dev/gemini-api/docs/batch-api), [Gemini Long Decode](https://ai.google.dev/gemini-api/docs/long-decode), [Gemini Preise](https://aistudio.google.com/docs/pricing), [Gemini Code-Ausführung](https://ai.google.dev/gemini-api/docs/code-execution), [OpenAI Batch](https://developers.openai.com/api/docs/guides/batch), [Claude Batch](https://platform.claude.com/docs/en/build-with-claude/batch-processing), [Claude Code-Ausführung](https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool).

## Weiterführende Dokumentation

- [`docs/architecture.md`](docs/architecture.md) – Vergleich der GUI- & API-Optionen, ADR-001, Ubuntu/Wayland/NVIDIA-Hinweise, Datenmigration, Rust-Kompass für Java-/Scala-Entwickler und Roadmap (M1–M5).
- [`docs/development.md`](docs/development.md) – Lokales Setup, Konventionen, Teststrategie, CI-Pipeline und Dependabot.

## Ursprung & Verweis

Entstanden als Nachfolge-Architektur zu [longliveenduro/ai-batch-ui#143](https://github.com/longliveenduro/ai-batch-ui/issues/143).
