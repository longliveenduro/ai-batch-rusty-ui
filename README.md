# AI Batch Rusty UI

Native Ubuntu-26.04-Desktop-Anwendung (Wayland) in **Rust (Tauri v2 + Svelte 5)** für asynchrone **AI Batch APIs** (Gemini, OpenAI, Claude) – Nachfolger von [longliveenduro/ai-batch-ui](https://github.com/longliveenduro/ai-batch-ui) (siehe [Issue #143](https://github.com/longliveenduro/ai-batch-ui/issues/143)).

## Ziele

- **Einzelnes Desktop-Paket (`.deb`)** für Ubuntu 26.04 (Wayland) – kein separat startendes Front- und Backend, keine Python-Runtime nötig.
- **Online-APIs der großen Anbieter:** Google Gemini (Batch & Hintergrund / Long Decode), OpenAI (Batch) und Anthropic Claude (Message Batches). Keine lokalen Modelle.
- **Weboberflächen-Komfort für LLM-Antworten:** GFM-Markdown, Syntax-Highlighting, Code-Boxen mit **Kopieren**-Button; für M3 geplant: Mermaid-Diagramme, KaTeX-Formeln, Inline-Bildvorschau und Artefakt-Karten (PDF, Office-Dokumente) zum Öffnen per System-App.
- **Hintergrund-Verarbeitung ohne Tab-Abbruch:** Persistentes `tokio`-Polling in der Rust-Schicht ersetzt den Streamlit-Rerun-Zyklus.
- **Zukunftssicher für Live-Chat & Drive:** `LiveChatProvider`-Trait für optionalen Streaming-Chat ist bereits vorgesehen (M4), Google-Drive-Integration folgt separat (M5).
- **Nahtlose Migration aus `ai-batch-ui`:** Direkte Unterstützung von `conf/prices.toml` und Import bestehender `data/batch_jobs.json`-Verläufe in die lokale SQLite-Datenbank; API-Keys werden sicher im Ubuntu-Schlüsselbund (Secret Service / GNOME Keyring) gespeichert.

## Aktueller Stand (Meilenstein M2 – Gemini aktiv)

Bereits umgesetzt:

- **Architektur-Evaluierung & ADR:** [`docs/architecture.md`](docs/architecture.md)
- **Entwicklerhandbuch:** [`docs/development.md`](docs/development.md)
- **Rust-Fachlogik (`crates/aibui-core`):** Modelle, Preise (Stand 18.12.2026), `prices.toml`-Parser, Kostenschätzung, Dateityp-Validierung, `BatchProvider`- & `LiveChatProvider`-Traits, SQLite-Persistenz (Schema v3 inkl. `file_upload_cache` und `file_paths_json`), Legacy-Import (`batch_jobs.json`), Keyring-Speicher mit Env-Fallback, HTTP-Schicht (`reqwest`, Timeouts, IPv4-first-DNS), Secret-maskierendes `tracing`-Logging, Artefakt-Ablage, Auto-Naming-Logik, Gesprächsverlauf (`talk.rs`) sowie Google-Gemini-Provider (Batch & Hintergrund/Long Decode).
- **Hintergrund-Orchestrierung & Desktop-App (`crates/aibui-core/src/jobs/`, `apps/desktop`):** Asynchroner Job-Start per Tauri-Command, persistente `tokio`-Polling-Schleife (10-Sekunden-Takt, Stopp nach 3 Fehlern in Folge bzw. sofort bei HTTP 403/404, Wiederaufnahme laufender Jobs nach App-Neustart), Live-Updates über Tauri-Events (`job-event`) unabhängig vom aktiven Tab, nativer Datei-Dialog via `tauri-plugin-dialog` (XDG Desktop Portal) sowie Verlaufsaktionen (*Abbrechen*, *Löschen* inkl. Artefakte, *Eingaben übernehmen*, *Gespräch fortsetzen*).
- **CI (`.github/workflows/ci.yml`):** Prüfungen für `aibui-core`, Frontend (`svelte-check` + Vite-Build) und den vollständigen Tauri-v2-Workspace auf Linux.

> **Hinweis:** Über die generische `DefaultProviderFactory` ist aktuell **Google Gemini** (Batch & Hintergrund) freigeschaltet. **OpenAI** (#4) und **Claude** (#5) folgen in eigenen PRs und zeigen bis dahin eine klare Meldung in der Oberfläche. Auto-Naming-UI sowie Titel-/Beschreibungsbearbeitung folgen in #14.

## Projektstruktur

```text
ai-batch-rusty-ui/
├── Cargo.toml                  # Cargo-Workspace (default-members: crates/aibui-core)
├── crates/
│   └── aibui-core/             # 100 % Rust, GUI-frei, offline testbar
│       └── src/
│           ├── error.rs        # CoreError (deutsche Fehlermeldungen)
│           ├── logging.rs      # tracing-Logging mit Secret-Maskierung & Rotation
│           ├── http.rs         # reqwest-Client (Timeouts, IPv4-first-DNS)
│           ├── file_cache.rs   # SHA-256-Datei-Upload-Cache mit TTL-Prüfung
│           ├── artifacts.rs    # Atomare Artefakt-Ablage (<data_dir>/artifacts/)
│           ├── naming.rs       # Auto-Naming & Gesprächsverlauf-Erkennung
│           ├── talk.rs         # Gesprächsverlauf-Formatierung („Gespräch fortsetzen“)
│           ├── jobs/           # JobRunner, Polling-Policy, Factory, Events, Reuse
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
│       ├── src/                # Svelte-5-UI & MarkdownView (marked + highlight.js)
│       └── src-tauri/          # Tauri-v2-Host, Commands, Wayland-Quirk, .deb-Config
├── docs/
│   ├── architecture.md         # Evaluierung, ADR-001, Rust-Kompass & Roadmap
│   └── development.md          # Ubuntu-Setup, Workflow, Tests & CI
└── .github/workflows/ci.yml    # GitHub Actions CI
```

## Schnellstart

### 1. Fachlogik (`aibui-core`) prüfen & testen

Benötigt lediglich eine aktuelle Rust-Toolchain (`rustup update stable`, empfohlen ≥ 1.85):

```bash
cargo test
cargo clippy -p aibui-core --all-targets -- -D warnings
```

Durch `default-members = ["crates/aibui-core"]` im Workspace-`Cargo.toml` läuft `cargo test` auch ohne installierte GTK-/WebKit-Header.

### 2. Frontend entwickeln (Browser-Vorschau mit Mock-Fallback)

Benötigt Node.js ≥ 20:

```bash
cd apps/desktop
npm install
npm run check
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

## Weiterführende Dokumentation

- [`docs/architecture.md`](docs/architecture.md) – Vergleich der GUI- & API-Optionen, ADR-001, Ubuntu/Wayland/NVIDIA-Hinweise, Datenmigration, Rust-Kompass für Java-/Scala-Entwickler und Roadmap (M1–M5).
- [`docs/development.md`](docs/development.md) – Lokales Setup, Konventionen, Teststrategie und CI-Pipeline.

## Ursprung & Verweis

Entstanden als Nachfolge-Architektur zu [longliveenduro/ai-batch-ui#143](https://github.com/longliveenduro/ai-batch-ui/issues/143).
