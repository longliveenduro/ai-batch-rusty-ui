# AI Batch Rusty UI

Native Ubuntu-26.04-Desktop-Anwendung (Wayland) in **Rust (Tauri v2 + Svelte 5)** für asynchrone **AI Batch APIs** (Gemini, OpenAI, Claude) – Nachfolger von [longliveenduro/ai-batch-ui](https://github.com/longliveenduro/ai-batch-ui) (siehe [Issue #143](https://github.com/longliveenduro/ai-batch-ui/issues/143)).

## Ziele

- **Einzelnes Desktop-Paket (`.deb`)** für Ubuntu 26.04 (Wayland) – kein separat startendes Front- und Backend, keine Python-Runtime nötig.
- **Online-APIs der großen Anbieter:** Google Gemini (Batch & Hintergrund / Long Decode), OpenAI (Batch) und Anthropic Claude (Message Batches). Keine lokalen Modelle.
- **Weboberflächen-Komfort für LLM-Antworten:** GFM-Markdown, Syntax-Highlighting, Code-Boxen mit **Kopieren**-Button, **Klartext-Kopie**, **Mermaid-Diagramme** (offline, Quelltext-Fallback), **KaTeX-Formeln** (währungssicher), vollständiger **Markdown-Export** mit sicherem `file_stem`, Inline-Bildvorschau (PNG/JPG/WEBP/GIF/SVG), **PDF-Schnellansicht** (`pdfjs-dist`, lokaler Worker) und Artefakt-Karten (Office-Dokumente) zum Speichern und Öffnen per System-App (`xdg-open`).
- **Hintergrund-Verarbeitung ohne Tab-Abbruch:** Persistentes `tokio`-Polling in der Rust-Schicht ersetzt den Streamlit-Rerun-Zyklus.
- **Zukunftssicher für Live-Chat & Drive:** Optionaler **Live-/Streaming-Chat** (M4) ist für Gemini, OpenAI und Claude umgesetzt (`LiveChatProvider` & SSE); die **Google-Drive-Integration** (M5, #9) importiert PDFs und Google-Dokumente per Desktop-OAuth2 (PKCE) direkt über den gemeinsamen `FilePicker`.
- **Nahtlose Migration aus `ai-batch-ui`:** Direkte Unterstützung von `conf/prices.toml` und Import bestehender `data/batch_jobs.json`-Verläufe in die lokale SQLite-Datenbank; API-Keys werden sicher im Ubuntu-Schlüsselbund (Secret Service / GNOME Keyring) gespeichert.

## Aktueller Stand (Meilenstein M4 – Live-/Streaming-Chat umgesetzt)

Bereits umgesetzt:

- **Architektur-Evaluierung & ADRs:** [`docs/architecture.md`](docs/architecture.md) (ADR-001) sowie [`docs/google-pro-account-evaluation.md`](docs/google-pro-account-evaluation.md) (ADR-002 zur Nutzung eines privaten Google-AI-Pro-Accounts, #67, inkl. kompaktem Hinweis in `SettingsPanel.svelte`)
- **Entwicklerhandbuch:** [`docs/development.md`](docs/development.md)
- **Rust-Fachlogik (`crates/aibui-core`):** Modelle, Preise (Stand 18.12.2026), `prices.toml`-Parser, Kostenschätzung, Dateityp-Validierung, `BatchProvider`- & `LiveChatProvider`-Traits, SQLite-Persistenz (Schema v6 inkl. `file_upload_cache`, `file_paths_json`, `job_rows.thinking`, `job_rows.replay_steps_json` und `jobs.container_id`), Legacy-Import (`batch_jobs.json`), Keyring-Speicher mit Env-Fallback, HTTP-Schicht (`reqwest`, Timeouts inkl. Streaming-Preset, IPv4-first-DNS), Secret-maskierendes `tracing`-Logging, Artefakt-Ablage inkl. Typ-/MIME-Klassifikation und sicherem Lesen/Kopieren, vollständiger Markdown-Export (`export.rs`), Auto-Naming-Logik, Gesprächsverlauf (`talk.rs`), Google-Gemini-Provider (Batch & Hintergrund/Long Decode) sowie **Live-/Streaming-Chat-Provider (`live_chat/`) für Gemini, OpenAI und Claude** (SSE-Streaming, Files-API-Upload mit SHA-256-Cache, Gemini-/Claude-Code-Ausführung inkl. lokaler Artefakt-Ablage, Container-Wiederverwendung & `pause_turn`-Fortsetzung bei Claude, optionales Claude-1h-Prompt-Caching, `LiveChatRunner` mit Abbruch & Batch-Poller-Isolation).
- **Hintergrund-Orchestrierung & Desktop-App (`crates/aibui-core/src/jobs/`, `apps/desktop`):** Asynchroner Job-Start per Tauri-Command, persistente `tokio`-Polling-Schleife (10-Sekunden-Takt, Wiederverwendung gecachter Anbieter-Clients über Abfragezyklen mit Invalidierung bei API-Key-Änderung/-Löschung, Stopp nach 3 Fehlern in Folge bzw. sofort bei HTTP 403/404, Wiederaufnahme laufender Jobs nach App-Neustart), Live-Updates über Tauri-Events (`job-event`) unabhängig vom aktiven Tab, transparente Laufstatus-Anzeige für laufende Jobs (`JobRunningStatus.svelte`: Anbieter-Status, Laufzeit, letzte erfolgreiche Prüfung mit Warnung bei Stillstand, Hinweis auf erwartete Dauer, „Jetzt prüfen“), **Desktop-Benachrichtigungen bei Job-Abschluss** (`tauri-plugin-notification`, Wayland/Ubuntu-kompatibel; Ein-/Aus-Schalter und Test-Button in „Import & Einstellungen“, Klick holt das Fenster nach vorn und öffnet den Job), nativer Datei-Dialog via `tauri-plugin-dialog` (XDG Desktop Portal) sowie Verlaufsaktionen (*Abbrechen*, *Löschen* inkl. Artefakte, *Eingaben übernehmen*, *Gespräch fortsetzen*).
- **Tests, CI & Releases (`.github/workflows/ci.yml`, `.github/workflows/release.yml`):** Offline-Tests für `aibui-core`, Frontend (Vitest + `@testing-library/svelte` in `apps/desktop/`), Tauri-IPC (`tauri::test` in `apps/desktop/src-tauri/tests/ipc_commands.rs`), Produktiv-Checks ohne `[dev-dependencies]` (`--lib`, `--bins`, `--no-default-features` analog `tauri dev`), automatische Tauri-v2-Versionsparitätsprüfung (`npm run check:tauri-parity` zwischen `Cargo.lock` und `apps/desktop/package-lock.json`), vereinheitlichte Release-Versionsprüfung (`npm run check:version` über `Cargo.toml` `[workspace.package]` & `apps/desktop/package.json` inkl. Vererbungsprüfung für Member-Crates/`tauri.conf.json`, beim Release tag-gesteuert via `--sync-tag`, lokal optional `npm run version:set -- X.Y.Z`; Laufzeitversion in App-Kopfzeile, HTTP-`User-Agent` und Logging direkt aus dem Git-Tag `v*` abgeleitet), `cargo-deny`-Prüfung (`deny.toml` für RustSec-Advisories inkl. `yanked`/`unmaintained`/`unsound`, Lizenzen, Bans & Quellen), ESLint- und Durchschnitts-/Modul-Komplexitätsprüfung (`npm run lint` inkl. `complexity-report.mjs --check`, sowie `npm run lint:report` in der Job-Summary), `svelte-check`, Vite-Build, den vollständigen Tauri-v2-Workspace auf Linux sowie eine reproduzierbare Ubuntu-26.04-`.deb`-Release-Pipeline inkl. `SHA256SUMS.txt` und `apt-get`-Smoketest (durchgängig Node-24-Actions ohne Node-20-Deprecation-Warnungen).
- **Abhängigkeits-Updates & Sicherheit (`.github/dependabot.yml`):** Wöchentliche Dependabot-Updates für den Cargo-Workspace (`/`), das Frontend (`npm` in `/apps/desktop`) und GitHub Actions (`/`) mit 7-Tage-Cooldown, Minor-/Patch-Gruppierung (Major einzeln), separaten Tauri-Gruppen (`tauri-rust` / `tauri-frontend`) sowie aktivierten Dependabot Alerts & Security Updates.

> **Hinweis:** Über die generische `DefaultProviderFactory` ist im **Batch-/Hintergrund-Modus** aktuell **Google Gemini** freigeschaltet; **OpenAI** (#4) und **Claude** (#5) folgen in eigenen PRs und zeigen bis dahin eine klare Meldung in der Oberfläche. Im neuen **Live-Chat-Tab (M4, #8, #71, #72, #77, #79, #80, #84, #85)** stehen alle drei Anbieter (**Gemini, OpenAI, Claude**) mit SSE-Streaming, Dateianhängen (Files API + SHA-256-Cache; **Claude Files API GA ohne Beta-Header**, mit `expires_in_seconds` = 72 h und Remote-Ablaufprüfung auf `expires_at`, #79), ein-/ausklappbarem Denkprozess, zuverlässigem Stream-Abbruch, SQLite-Persistenz, „Aus Batch-Antwort Live-Chat starten“, **Komfortfunktionen (#71)** (nicht-blockierendes Auto-Naming beim ersten Turn, „Antwort neu generieren“ / Retry in-place inkl. Wiederherstellung nach App-Abbruch, „Gesamten Verlauf kopieren“, direkter Markdown-Export, Multi-Turn-Thinking-Hinweis und Eingabeschutz bei „Neuer Chat“) sowie **Code-Ausführung & Prompt-Cache (#72, #77, #80, #84, #85)** bereit: Gemini-Inline-Bilder aus dem SSE-Stream und heruntergeladene Claude-Sandbox-Dateien (`code_execution_20260521` ohne Beta-Header; `bash_code_execution_tool_result` / `code_execution_tool_result` via `/v1/files/{id}/content`, #80) werden atomar unter `<data_dir>/artifacts/` gesichert und direkt als `ArtifactCard` im Chat sowie im Tab „Jobs & Ergebnisse“ angezeigt; bei aktivierter Claude-Code-Ausführung weist ein unaufdringlicher UI-Hinweis samt Tooltip (`ProviderSpec.code_execution_hint` in `FeatureToggles.svelte`) darauf hin, dass nur Dateien direkt auf oberster Ebene in `$OUTPUT_DIR` erscheinen – ohne Systemanweisung oder Prompt-Cache-Prefix zu verändern (#80). **Sandbox-`container_upload` (#85):** Bei aktivierter Claude-Code-Ausführung werden Analysedateien und moderne Office-Formate (`.csv`, `.tsv`, `.xlsx`, `.xls`, `.json`, `.xml`, `.docx`, `.pptx`) als `container_upload`-Block (`{"type": "container_upload", "file_id": "..."}`) in stabiler Prompt-Cache-Prefix-Reihenfolge (inkl. `cache_control` auf dem letzten Dateiblock) in die Python-Sandbox übergeben; `.xlsx`, `.xls`, `.docx` und `.pptx` sind bei Claude ausschließlich mit aktivierter Code-Ausführung zulässig (ohne Code-Ausführung bleiben `.csv`/`.tsv`/`.json`/`.xml`, PDF und Bilder unverändert `document`/`image`, während `.doc`, `.odt` und `.ppt` weiterhin abgelehnt werden). Textbasierte Analyseformate werden beim Upload zur SHA-256-Cache-Kompatibilität weiter als `text/plain` (mit Original-Dateinamen) hochgeladen, binäre moderne Office-Dateien mit ihren kanonischen MIME-Typen. Ein UI-Kostenhinweis (`ProviderSpec.code_execution_cost_hint` in `FeatureToggles.svelte`, hervorgehobene Warnbox bei erkannten Sandbox-Dateien) weist darauf hin, dass vorab in den Container geladene Dateien laut Anthropic-Doku Container-Abrechnung (mind. 5 Min., außerhalb des Freikontingents `0,05 USD/h`) auch ohne Tool-Aufruf auslösen. **Container-Wiederverwendung & `pause_turn` (#84):** Im Claude-Live-Chat wird `container.id` (`container_…`) aus `message_start`/`message_delta` je Sitzung in SQLite (Schema v5, `jobs.container_id`) gespeichert und in Folgerunden bei aktiver Code-Ausführung automatisch mitgesendet, sodass Sandbox-Dateien (und bei Programmatic Tool Calling auch Python-REPL-Zustände) erhalten bleiben und nachträglich nach `$OUTPUT_DIR` kopiert werden können; abgelaufene oder nicht verfügbare Container werden sowohl bei HTTP `400`/`404`/`410` (bzw. SSE-`error`) als auch bei dem live beobachteten HTTP-200-`unavailable`-Werkzeugfehler (`*_code_execution_tool_result_error` mit `error_code: "unavailable"`) sauber zurückgesetzt (einmaliger automatischer Retry ohne `container` vor erstem Output bzw. Ignorieren der zurückgespiegelten toten ID nach bereits gestreamtem Intro-Text). Ein `stop_reason: "pause_turn"` wird mit exakt rekonstruierten Assistant-Content-Blöcken (inkl. `thinking`-Signatur & `server_tool_use`-JSON-Input) und summierter Token-Usage bis zu 4-mal automatisch fortgesetzt (`CLAUDE_MAX_PAUSE_TURN_CONTINUATIONS = 4`, 5 Requests gesamt); danach endet die Runde sauber als `PAUSE_TURN` mit erhaltenem Container und transparentem Warnhinweis/Badge. Fehlgeschlagene Claude-Artefakt-Downloads lassen sich per „Erneut herunterladen“ gezielt und atomar nachladen (#77, mit lokalem `saved_artifact`-Cache-Hit, `JobStore::update_row_file`, Secret-Maskierung und deutschen Fehlermeldungen für `400 file_not_downloadable` / `404`), ohne die Chat-Antwort oder andere Dateien zu verändern. **Gemini Interactions API (#132):** Der Gemini-Live-Chat streamt über `POST /v1beta/interactions` und bleibt zustandslos (`store: false`, keine serverseitige Gesprächsspeicherung): Frühere Antworten gehen samt unveränderter `thought`-/`signature`-Blöcke in die Folgerunde (`job_rows.replay_steps_json`, ohne Base64-Bilddaten); `tools`, `system_instruction` und `generation_config` bleiben dabei über alle Runden stabil. Claude unterstützt zudem optionales 1h-Prompt-Caching (`cache_control: { type: "ephemeral", ttl: "1h" }`) auf dem Datei-Prefix (gesichert in `jobs.cache_enabled` / `jobs.code_enabled`). Für **Gemini-4-Modelle** lässt sich das implizite Prompt-Caching im Hintergrund-Modus (Standard: aus) und im Live-Chat (Standard: an) pro Job steuern (#98; deaktiviert wird in beiden Fällen `cache_control: { "mode": "off" }` gesendet); Batch-Jobs sind von den ab 12.01.2027 geltenden Schreibgebühren (1,25× Eingabepreis, mind. 5 Min. TTL, Lesen 0,05×) ausgenommen und zeigen keine Checkbox. Ab dem 12.01.2027 schätzt die Kostenberechnung aktiviertes Gemini-4-Caching außerhalb von Batch konservativ mit 1,25× Eingabepreis für ungecachte Eingabe-Token ab 4.096 Token. Auto-Naming-UI (inkl. Persistenz im WebView-`localStorage`), Titel-/Beschreibungsbearbeitung, erweiterte Verlaufssuche (#14), Zeilenfehler, Abschluss-Warnungen (`finish_notice`), Kostenaufschlüsselung inkl. Betriebsart-Vergleich und Lauf-Metadaten (#23), **Rich-LLM-Rendering (Mermaid, KaTeX, Klartext-Kopie), Markdown-Export mit `JobEntryDto::file_stem` und Artefakt-Vorschau/-Verwaltung** (#7, #21) sowie **gesendete Anfrage im Detail, kopierbarer Verlaufstext und aufklappbare Roh-Usage-Ansicht (`usage.raw`)** (#26) sind umgesetzt.

## Projektstruktur

```text
ai-batch-rusty-ui/
├── Cargo.toml                  # Cargo-Workspace (default-members, [workspace.package/.dependencies])
├── deny.toml                   # cargo-deny-Regeln (Advisories, Lizenzen, Bans, Quellen)
├── crates/
│   └── aibui-core/             # 100 % Rust, GUI-frei, offline testbar
│       └── src/
│           ├── version.rs      # Einheitliche Tag-basierte APP_VERSION (Single Source of Truth)
│           ├── error.rs        # CoreError (deutsche Fehlermeldungen)
│           ├── logging.rs      # tracing-Logging mit Secret-Maskierung & Rotation
│           ├── http.rs         # reqwest-Client (Timeouts, IPv4-first-DNS)
│           ├── file_cache.rs   # SHA-256-Datei-Upload-Cache mit TTL-Prüfung
│           ├── artifacts.rs    # Atomare Artefakt-Ablage, MIME/Typ, sicheres Lesen/Kopieren
│           ├── drive/          # Optionale Google-Drive-Integration (OAuth2 PKCE, API v3, Keyring)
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
│       │   └── lib/            # Sidebar, NewJobForm, NewJobOptions, FeatureToggles, JobList,
│       │                       # JobDetail, JobMetaBar, JobDetailsEditor, JobRequestDetails,
│       │                       # JobCostSummary, JobRowCard, LiveChatView, LiveChatTurnCard,
│       │                       # VerbatimTextBox, SettingsPanel, FilePicker, MarkdownView,
│       │                       # ArtifactCard, PdfQuickView, api, artifacts, clipboard, markdown,
│       │                       # DrivePicker, DriveSettingsCard, drive,
│       │                       # math, mermaid, pdfPreview, plaintext, jobState, liveChatState,
│       │                       # liveChatFormat, talk, demo, format, naming, status
│       ├── eslint.config.js    # ESLint 9 + eslint-plugin-svelte + Komplexitätsgrenzen
│       ├── scripts/            # complexity-report.mjs, check-tauri-parity.mjs & check-release-version.mjs
│       └── src-tauri/          # Tauri-v2-Host, Commands, Wayland-Quirk, .deb-Config
├── docs/
│   ├── architecture.md         # Evaluierung, ADR-001/ADR-002, Rust-Kompass & Roadmap
│   ├── development.md          # Ubuntu-Setup, Workflow, Tests & CI
│   └── google-pro-account-evaluation.md # Evaluation & ADR-002: Google AI Pro (#67)
└── .github/
    ├── dependabot.yml          # Wöchentliche Updates (Cargo, npm, GitHub Actions)
    └── workflows/
        ├── ci.yml              # GitHub Actions CI
        └── release.yml         # Ubuntu-26.04-.deb-Release-Pipeline (v*-Tags)
```

## Installation & Upgrade (Ubuntu 26.04 LTS, Wayland)

1. **Paket und Prüfsumme herunterladen:** Von der jeweiligen [GitHub-Release-Seite](https://github.com/longliveenduro/ai-batch-rusty-ui/releases) die Dateien `ai-batch-rusty-ui_<version>_amd64.deb` und `SHA256SUMS.txt` in dasselbe Verzeichnis laden.
2. **Integrität prüfen und installieren (oder upgraden):**

   ```bash
   sha256sum -c SHA256SUMS.txt
   sudo apt install ./ai-batch-rusty-ui_<version>_amd64.deb
   ```

   Dasselbe Kommando führt sowohl die Erstinstallation als auch ein Upgrade auf eine neuere Version durch. Lokale Daten (`~/.local/share/ai-batch-rusty-ui/`), Konfiguration (`~/.config/ai-batch-rusty-ui/`) und Einträge im GNOME Keyring bleiben beim Upgrade vollständig erhalten.
3. **Starten:** Über den GNOME-App-Starter (**AI Batch Rusty UI**) oder im Terminal per `ai-batch-rusty-ui`.
4. **Wayland / NVIDIA-Hinweis:** Unter Wayland setzt die App automatisch `WEBKIT_DISABLE_DMABUF_RENDERER=1`, um weiße Fenster oder Wayland-Protocol-Error-71 mit NVIDIA-GPUs zu vermeiden. Zum gezielten Testen lässt sich das Verhalten über `WEBKIT_DISABLE_DMABUF_RENDERER=0 ai-batch-rusty-ui` überschreiben.
5. **Laufzeitabhängigkeiten:** `Depends` enthält `libwebkit2gtk-4.1-0` und `libgtk-3-0` (auf Ubuntu 26.04 automatisch erfüllt durch `libgtk-3-0t64` über `Provides: libgtk-3-0`). Über `Recommends` werden `xdg-utils`, `gnome-keyring` und `xdg-desktop-portal` empfohlen.
6. **Saubere Deinstallation:**

   ```bash
   sudo apt remove ai-batch-rusty-ui
   ```

   Das Binary, die `.desktop`-Datei und die Icons werden entfernt; die persönlichen Nutzerdaten unter `~/.local/share/ai-batch-rusty-ui/` und `~/.config/ai-batch-rusty-ui/` bleiben erhalten und können bei Bedarf manuell gelöscht werden.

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

**Live-Chat-SSE-Provider gegen die echten APIs geprüft (25.12.2026, via `crates/aibui-core/tests/live_chat_live.rs` mit `#[ignore]`, Keys aus dem Ubuntu-Schlüsselbund):**

- **Gemini (`gemini-helium`):** PDF-Upload (`3,39 s` → Ablauf `+48 h`) und SHA-256-Cache-Wiederverwendung (`511,47 ms`, identische File-URI). SSE-Stream (`:streamGenerateContent?alt=sse`, `medium`): `4,33 s`, `thinking_deltas=1` (`266` Zeichen), `text_deltas=5` (`175` Zeichen), `finish=STOP`, PDF-Code & Ergebnis `391` korrekt, `usage=(in=639, cached=0, think=248, out=102, tool=0)` (Messung noch mit dem früheren `generateContent`-Endpunkt, vor #132). *Hinweis:* Auf sehr kurzen Prompts mit `effort=low` kamen trotz `thoughtsTokenCount=161` keine separaten Thought-Deltas (`thinking_deltas=0`), auf `medium` sowie beim längeren Abbruch-Prompt (`low`) dagegen schon. Stream-Abbruch (`LiveChatRunner::cancel`, `low`): `total=5,04 s`, `cancel_to_stop=3,63 ms` (`3` Thinking-Deltas), `status=Cancelled`, `finish=CANCELLED`.
- **OpenAI (`gpt-6-luna`):** PDF-Upload (`/v1/files`, `purpose=user_data`, `expires_after=72 h`, `1,60 s`, Ablauf `+72 h`) und Cache-Wiederverwendung (`914,46 ms`, identische File-ID). SSE-Stream (`/v1/responses`, `medium`): `7,59 s`, `thinking_deltas=86` (`390` Zeichen), `text_deltas=46` (`96` Zeichen), `finish=STOP`, PDF-Code & Ergebnis `391` korrekt, `usage=(in=116, cached=0, think=57, out=52, tool=0)` bei `raw.output_tokens=109` und `raw.output_tokens_details.reasoning_tokens=57` (`reasoning_tokens`-Trennung bestätigt; `input_tokens_details.cache_write_tokens` bleibt in `usage.raw` erhalten). Stream-Abbruch (`LiveChatRunner::cancel`, `low`): `total=3,72 s`, `cancel_to_stop=998,38 µs` (`11` Text-Deltas), `status=Cancelled`, `finish=CANCELLED`.
- **Claude (`claude-haiku-5-5`, initial mit Beta-Header `files-api-2025-04-14`, inzwischen auf GA migriert – siehe #79 unten):** PDF-Upload (`/v1/files`, `660,21 ms`, Ablauf `+72 h`) und Cache-Wiederverwendung inkl. `GET /v1/files/{id}` (`363,35 ms`, identische File-ID). SSE-Stream (`/v1/messages`, `medium`, nach Fix): `2,03 s`, `thinking_deltas=21` (`192` Zeichen), `text_deltas=15` (`137` Zeichen), `finish=STOP`, PDF-Code & Ergebnis `391` korrekt, `usage=(in=1724, cached=0, think=74, out=91, tool=0)` bei `raw.output_tokens=165` und `raw.output_tokens_details.thinking_tokens=74`; `cache_creation` (`ephemeral_5m_input_tokens`, `ephemeral_1h_input_tokens`) blieb nach `message_delta` vollständig in `usage.raw` erhalten. Stream-Abbruch (`LiveChatRunner::cancel`, `low`, nach Fix): `total=1,82 s`, `cancel_to_stop=3,34 ms` (`6` Thinking-Deltas), `status=Cancelled`, `finish=CANCELLED`.
- **Behobene Abweichung im Wire-Format:** Bei Claude 5 liefert `thinking: { "type": "adaptive" }` ohne `display` standardmäßig `"omitted"` (Denk-Tokens wurden berechnet, aber `thinking_deltas=0`). `crates/aibui-core/src/live_chat/claude.rs` sendet nun `display: "summarized"` (abgesichert per Offline-Regressionstest in `crates/aibui-core/tests/live_chat.rs`).
- **Code-Ausführung (Artefakte) & Claude-1h-Prompt-Cache im Live-Chat geprüft (25.12.2026, #76, via `live_chat_live.rs`):**
  - **Gemini Code-Ausführung (`gemini-helium`, `enable_code_execution: true`):** `4,96 s`, `finish=STOP`, `text_deltas=4`, `usage=(in=315, cached=0, think=0, out=133, tool=2817)` (`toolUsePromptTokenCount`: `TEXT=689`, `IMAGE=2128`), `bild-1.png` (`10.755` B, PNG-Signatur und `RowFile.size` geprüft, kein Base64 in `JobRow`), `\n\n`-Texttrennung rund um Code-/Bild-Blöcke bestätigt (`0,005695 USD`).
  - **Claude 1h-Prompt-Cache (`claude-haiku-5-5`, 6-seitiges PDF `49.349` B, `enable_prompt_cache: true`, ohne Extra-Beta-Header):** Runde 1 (`1,27 s`): `usage=(in=22238, cached=0, out=15)`, `cache_creation.ephemeral_1h_input_tokens=22201`, `ephemeral_5m_input_tokens=0`, `input_tokens=37` (`0,004451 USD`). Runde 2 (`1,04 s`): `usage=(in=22284, cached=22201, out=15)`, `cache_read_input_tokens=22201`, `cache_creation_input_tokens=0`, `input_tokens=83` (`0,000237 USD`, ~95 % günstiger). Beide Codes korrekt extrahiert.
  - **Claude Code-Ausführung & Files API (`claude-haiku-5-5`, `enable_code_execution: true`):** `9,03 s`, `finish=STOP`, `text_deltas=25`, `progress_steps=1` (`"Lade erzeugte Datei 1/1 herunter …"`), `usage=(in=6802, cached=0, out=552, tool=0)`, `chart.png` (`19.163` B, `file_01CHjqzzALQ14eLpgiSdxwYv`, PNG-Signatur, lokaler `saved_artifact`-Cache-Hit, kein Base64 in `JobRow` oder `Progress`-Events), `\n\n`-Texttrennung bestätigt (`0,000956 USD`). *Praxishinweis:* In der `code_execution_20250825`-Sandbox ist `pwd = /`; nur Dateien direkt in `$OUTPUT_DIR` (`/files/output/<hash>/`) erscheinen mit `file_id` in `bash_code_execution_result.content[]`.
  - **Claude Files API GA-Migration verifiziert (25.12.2026, #79, ohne `anthropic-beta: files-api-2025-04-14`, `POST /v1/files` mit `expires_in_seconds=259200`):**
    - Upload & Cache (`live_claude_stream_thinking_usage_and_file_cache`): `POST /v1/files` (`674,09 ms`, Server-`expires_at=2026-12-28T09:24:52Z`, exakt `+72 h`), Cache-Wiederverwendung inkl. `GET /v1/files/{id}`-Ablaufprüfung (`510,65 ms`, identische File-ID), SSE-Stream mit Datei-Block (`2,05 s`, `thinking_deltas=19`, `text_deltas=16`, `finish=STOP`, `usage=(in=1727, cached=0, think=72, out=100, tool=0)` bei `raw.output_tokens=172`, `thinking_tokens=72`).
    - Stream-Abbruch (`live_claude_stream_cancel`): `total=1,77 s`, `cancel_to_stop=3,18 ms` (`5` Thinking-Deltas).
    - 1h-Prompt-Cache (`live_claude_prompt_cache_1h_write_and_read`, `49.349` B PDF): R1 (`1,16 s`, `ephemeral_1h_input_tokens=22192`, `input_tokens=37`, `0,004448 USD`), R2 (`907,55 ms`, `cache_read_input_tokens=22192`, `input_tokens=81`, `0,000237 USD`).
    - Code-Ausführung & Metadaten-/Fehler-Proben (`live_claude_code_execution_artifact_download_and_error_codes`, `7,60 s`, `chart.png` `17.754` B, `0,000958 USD`): `GET /v1/files/{generated_id}` → `HTTP 200` (`id`, `filename: "chart.png"`, `expires_at: null`, `downloadable: true`, `size_bytes: 17754`, `mime_type: "image/png"`); `GET /v1/files/{uploaded_id}` → `HTTP 200` (`id`, `filename: "nicht-downloadbar.txt"`, `created_at` + exakt `72 h` als `expires_at`, `downloadable: false`, `size_bytes: 30`, `mime_type: "text/plain"`); `GET /v1/files/{uploaded_id}/content` → `HTTP 400` (`error.type: "invalid_request_error"`, `error.details.error_code: "file_not_downloadable"`); `GET /v1/files/{missing_id}/content` → `HTTP 404` (`error.type: "not_found_error"`).
    - *Hinweis:* In GA bleibt `expires_at` bei erzeugten Sandbox-Dateien `null` (immer als Feld vorhanden); abgelaufene Dateien liefern laut Anthropic-Doku auf `GET /v1/files/{id}` noch bis zu 30 Tage `HTTP 200` mit vergangenem `expires_at` (Content: `404 file_expired`), was `verify_remote_file` nun prüft. Keine Wire-Format-Abweichungen beobachtet.
  - **Claude Code-Ausführung auf `code_execution_20260521` aktualisiert (25.12.2026, #80, `live_claude_code_execution_artifact_download_and_error_codes`):**
    - *Entscheidung:* Direkt von `code_execution_20250825` auf **`code_execution_20260521`** aktualisiert (neueste offizielle Version laut Anthropic-Doku; identische Laufzeit und Wire-Format wie `code_execution_20260120` inkl. Python-REPL-Persistenz bei Container-Wiederverwendung und Programmatic Tool Calling, zusätzlich mit 90-s-Wall-Clock-Hinweis je Python-Zelle; kein `anthropic-beta`-Header erforderlich). Die `$OUTPUT_DIR`-Regel gilt unverändert, daher zeigt `FeatureToggles.svelte` bei Claude einen Tooltip und bei aktiviertem Toggle einen unaufdringlichen Inline-Hinweis ohne Prompt-/System-Mutation (Cache-Prefix bleibt stabil).
    - *Messwerte (`claude-haiku-5-5`, Key aus Schlüsselbund, ohne Beta-Header):* `8,81 s`, `finish=STOP`, `text_deltas=18`, `progress_steps=1` (`"Lade erzeugte Datei 1/1 herunter …"`), `usage=(in=6742, cached=0, think=0, out=476, tool=0)`, `usage_raw.server_tool_use={"web_fetch_requests":0,"web_search_requests":0}`, `chart.png` (`17.491` B, `file_01QpjPVnmAu5JuFFgLchBvf9`, PNG-Signatur, lokaler `saved_artifact`-Cache-Hit, `\n\n`-Texttrennung, `0,000912 USD`). GA-Files-API-Probes: `GET /v1/files/{generated_id}` → `HTTP 200` (`expires_at: null`, `downloadable: true`, `size_bytes: 17491`, `image/png`); `GET /v1/files/{uploaded_id}` → `HTTP 200` (`expires_at` = `created_at` + `72 h`, `downloadable: false`, `size_bytes: 30`, `text/plain`); `GET /v1/files/{uploaded_id}/content` → `HTTP 400` (`invalid_request_error`, `details.error_code: "file_not_downloadable"`); `GET /v1/files/{missing_id}/content` → `HTTP 404` (`not_found_error`). Keine Wire-Format-Abweichungen beobachtet.
  - **Claude Container-Wiederverwendung & ungültige Container-ID verifiziert (25.12.2026, #84, `live_claude_container_reuse_rescue_and_invalid_container_reset`, `claude-haiku-5-5`, Key aus Schlüsselbund):**
    - *Runde 1 (`4,13 s`, `0,000714 USD`):* Schrieb `RESCUE-20261225-175820-b7da16d8` per `bash_code_execution` nach `/tmp/rescue_probe.txt` (bewusst außerhalb von `$OUTPUT_DIR`, `files=[]`) und lieferte im SSE-Stream `container_019VX386y7XJv4jNNXD16n7a` (Prefix `container_…`).
    - *Runde 2 (`3,65 s`, `0,000682 USD`, ohne Marker im Prompt/Verlauf):* Reichte `container_019VX386y7XJv4jNNXD16n7a` mit, kopierte `/tmp/rescue_probe.txt` nach `$OUTPUT_DIR/rescue_probe.txt` und lud `file_011YBcT7rjhX7sptdcZivuFe` (`31` B, exakt `"RESCUE-20261225-175820-b7da16d8"`) herunter — echte Dateisystem-Persistenz über Runden hinweg nachgewiesen.
    - *Beobachtetes Wire-Format bei ungültiger Container-ID (`container_011111111111111111111111`):* Ohne Tool-Aufruf antwortete Anthropic mit `HTTP 200` und `container: null`. **Mit** `bash_code_execution`-Aufruf antwortete Anthropic ebenfalls mit **`HTTP 200`** (nicht `400`/`404`), lieferte `bash_code_execution_tool_result_error` (`error_code: "unavailable"`), spiegelte die tote Container-ID in `container.id` zurück und brach den Tool-Aufruf mit Entschuldigungstext ab. `claude_stream.rs` behandelt daher zusätzlich zu `HTTP 400`/`404`/`410` (bzw. SSE-`error`) auch diesen HTTP-200-`unavailable`-Fall (sofortiger Reset & einmaliger Retry vor erstem Output; Ignorieren der gespiegelten toten ID nach bereits gestreamtem Text).
    - *Runde 3 Auto-Reset (`3,22 s`, `0,000630 USD`):* Erkannte `unavailable` auf `container_011111111111111111111111`, sendete `Progress` (`"Sandbox-Container abgelaufen oder nicht verfügbar – starte neuen Container …"`), löste `container_updates=[None, Some("container_01UeSRZYUV4yU63EyigGQC1o")]` aus, wiederholte einmalig ohne `container` und lieferte sauber `"CONTAINER_OK"` (keine Secrets in Events/Zeilen).
  - **Claude `container_upload` verifiziert (26.12.2026, #91, `live_claude_container_upload_csv_xlsx_docx_cache_and_reuse`, `claude-haiku-5-5`, Key aus Schlüsselbund):**
    - *Uploads & Server-MIMEs (`POST /v1/files`, `GET /v1/files/{id}`, alle `downloadable: false`, `expires_at` = exakt `+72 h`):* `daten.csv` (`754,43 ms`, `sent_mime=text/plain`, `server_mime="text/plain"`, `69` B, SHA-256-Cache-Hit unter `daten-cache-check.csv` mit identischer `file_id`), `umsatz.xlsx` (`641,91 ms`, `application/vnd.openxmlformats-officedocument.spreadsheetml.sheet`, `2.512` B), `bericht.docx` (`488,09 ms`, `application/vnd.openxmlformats-officedocument.wordprocessingml.document`, `1.359` B) und `folien.pptx` (`573,80 ms`, `application/vnd.openxmlformats-officedocument.presentationml.presentation`, `2.790` B).
    - *Container-Eingabeverzeichnis & Bibliotheken (`code_execution_20260521`):* Alle vier Dateien lagen im dynamischen Hash-Eingabeverzeichnis `/files/input/<hash>/` (grüner Lauf: `/files/input/796ddbd9555e7e8c`, Erstdurchlauf: `/files/input/014adfd6a8186245`). `pandas`, `openpyxl`, `python-docx` und `python-pptx` waren vorinstalliert und lasen die Dateien ohne Fallback (`OK`).
    - *Runde 1 (`10,40 s`, `0,001519 USD`):* `finish=STOP`, `thinking_deltas=20`, `text_deltas=42`, alle vier Runde-1-Codes und Summe `400` korrekt, `/tmp/cu_reuse_probe.txt` angelegt, `container_updates=[Some("container_01HmZYiNq2d2zspVCoyVMdUb")]`, `usage=(in=8902, cached=5924, think=131, out=1721, tool=0)`.
    - *Runde 2 (`3,85 s`, `0,000894 USD`, unveränderter `container_upload`-Prefix & `container.id`):* `finish=STOP`, `thinking_deltas=18`, `text_deltas=14`, `container_updates=[]` (kein Container-Reset), `/tmp/cu_reuse_probe.txt` (`CSV-R2-…:XLSX-R2-…`) sowie `DOCX-TURN2` und `PPTX-TURN2` korrekt zurückgegeben, `usage=(in=8880, cached=5924, think=112, out=598, tool=0)`.
    - *`cache_control` (`1h`) & Beobachtung zu `usage.raw`:* `cache_control: { "type": "ephemeral", "ttl": "1h" }` direkt auf dem letzten `container_upload`-Block wurde ohne HTTP 400 akzeptiert. Im Erstdurchlauf (frisches Prefix) meldete `message_start` `cache_creation.ephemeral_1h_input_tokens=2962` (`ephemeral_5m_input_tokens=0`) bei `cache_read_input_tokens=2962`, während `message_delta` kumulatives `cache_creation_input_tokens=5436` lieferte, ohne das `cache_creation`-Detailobjekt zu aktualisieren. Im grünen Wiederholungslauf 37 s später (neue `file_id`s, gleiche System-/Tool-Basis) war `ephemeral_1h_input_tokens=0`, `cache_read_input_tokens=5924` (R1 & R2, `2 × 2962`) und `cache_creation_input_tokens=2364` (R1) bzw. `1847` (R2). `pricing.rs` (`claude_cache_writes`) bewertet diese Differenz bereits konservativ zum `1h`-Faktor; keine Code-Abweichung erforderlich.
  - **Kostenhinweis:** Summe der grünen Verifikationsläufe für #76 ca. `0,011 USD` (inkl. Diagnoselauf unter `0,02 USD`); der GA-Lauf für #79 lag für die drei bepreisten Ausgaben zusammen bei `0,005643 USD` (zuzüglich Stream- & Abbruch-Probe); der gezielte `code_execution_20260521`-Lauf für #80 lag bei `0,000912 USD`; der grüne Container-Reuse-/Reset-Lauf für #84 lag bei `0,002026 USD` (zuzüglich Direkt-Probes); der grüne `container_upload`-Lauf für #91 lag bei `0,002413 USD` (zuzüglich Erstdurchlauf nach Prompt-Präzisierung `0,002350 USD`).
- **Secret-Maskierung:** `mask_secrets` deckte alle drei echten Schlüsselbund-Keys (`Gemini`, `OpenAI`, `Claude`) ab; in Events und serialisierten `JobRow`-Einträgen traten keine unmaskierten Secrets auf.

**Lokaler Ubuntu-26.04.1-LTS-`.deb`-Build nicht-interaktiv geprüft (25.12.2026, #10, `npm run tauri build -- --bundles deb`):**

- **Paket & Metadaten:** `ai-batch-rusty-ui_0.1.0_amd64.deb` (`12.828.668 B` / `12,23 MiB`, `Package: ai-batch-rusty-ui`, `Version: 0.1.0`, `Architecture: amd64`, `Installed-Size: 32149`, `Maintainer: Chris Wewerka`, `Section: utils`, `Priority: optional`, `Homepage: https://github.com/longliveenduro/ai-batch-rusty-ui`, `Depends: libwebkit2gtk-4.1-0, libgtk-3-0`, `Recommends: xdg-utils, gnome-keyring, xdg-desktop-portal`).
- **Ubuntu-26.04-`t64`-Auflösung & `ldd`:** `libgtk-3-0t64` (`3.24.52-0ubuntu1`) erfüllt `libgtk-3-0` über `Provides`; `ldd` auf `usr/bin/ai-batch-rusty-ui` meldete kein `not found`, und alle gelinkten Bibliotheken liegen transitiv in der `Depends`-Closure von `libwebkit2gtk-4.1-0` und `libgtk-3-0t64`.
- **Inhalt, `.desktop` & Simulation:** `usr/bin/ai-batch-rusty-ui`, `usr/share/applications/AI Batch Rusty UI.desktop` (`desktop-file-validate`: Exit-Code `0`), Icons unter `usr/share/icons/hicolor/{32x32,128x128,256x256@2,512x512}/apps/ai-batch-rusty-ui.png` sowie `usr/lib/AI Batch Rusty UI/gstreamer-1.0/libgsttauriasset.so`. `apt-get --simulate install` endete sauber (`0 upgraded, 1 newly installed, 0 to remove`), `sha256sum -c SHA256SUMS.txt` meldete `OK` (`1a3c8fa418bc1565eb3b8f8d07d42bcfb9cb6241ea2a7568744c4044da1a4b1e`).
- **CI-Actions (Node 24):** Alle Actions in `ci.yml` und `release.yml` laufen nativ auf Node 24 (`actions/checkout@v7`, `actions/setup-node@v7`, `Swatinem/rust-cache@v2`, `actions/upload-artifact@v7`, `actions/download-artifact@v8`, `softprops/action-gh-release@v3`; `cargo-deny-action@v2` im Docker-Container) ohne Node-20-Deprecation-Warnungen.
- **Offen (eigenes Abnahme-Folgeticket):** Interaktiver Ubuntu-26.04-Abnahmetest mit `sudo apt install`, GNOME/Wayland-Start inkl. NVIDIA-DMA-BUF-Prüfung, GNOME-Keyring-Test, Upgrade-/Deinstallations-Durchlauf sowie erstes GitHub-Release-Tag `v0.1.0`.

**Google Drive (optional, M5, #9, #106):** Im offiziellen `.deb`-Release können App-seitige Desktop-OAuth2-Credentials zur Build-Zeit über GitHub-Secrets (`AIBUI_DRIVE_CLIENT_ID`, `AIBUI_DRIVE_CLIENT_SECRET`, optional `AIBUI_DRIVE_PROJECT_ID`) eingebettet werden — dann genügt ohne eigene `credentials.json` ein Klick auf **„Mit Google Drive verbinden“**. Alternativ (oder als Override über **Eigene Credentials nutzen…**) bietet der integrierte Einrichtungsassistent in **Import & Einstellungen → Google Drive** sowie direkt im `DrivePicker` die automatische Suche nach heruntergeladenen `credentials.json`-/`client_secret*.json`-Dateien (`Downloads`, `Dokumente`, `ai-batch-ui`), die Direkteingabe von Client-ID & Client-Secret (erzeugt `credentials.json` selbst mit `0600`), JSON-Paste inkl. Drag-&-Drop, den klassischen Dateidialog, 4 Direktlinks in die Google Cloud Console sowie einen Button zum Entfernen/Zurücksetzen auf den integrierten Client. Eine lokale `~/.config/ai-batch-rusty-ui/credentials.json` (`0600`) hat stets Vorrang vor eingebetteten Credentials (eine ungültige Datei wird explizit gemeldet statt still überschrieben); beim Wechsel der aktiven Client-ID wird das gespeicherte Token im Schlüsselbund bereinigt. Die Anmeldung startet ausschließlich nach explizitem Klick auf **„Mit Google Drive verbinden“** (Loopback `127.0.0.1:0` + PKCE `S256`); das OAuth-Token wird ausschließlich im Ubuntu-Schlüsselbund gespeichert (niemals in SQLite, Logs oder einer `token.json`). Im Status „Testing“ laufen Tokens nach 7 Tagen ab — bei `invalid_grant` zeigt die App eine klare deutsche Meldung samt Button **„Im Browser neu anmelden“**. Im gemeinsamen `FilePicker` („Neue Anfrage“ und „Live-Chat“) stehen aktuelle PDFs sowie Google Docs/Slides/Sheets (PDF-Export) und eingefügte Drive-Links/IDs bereit; importierte Dateien liegen unter `~/.local/share/ai-batch-rusty-ui/drive-imports/` und durchlaufen exakt dieselbe Anbieter-Endungsprüfung und SHA-256-Cache-Pipeline wie lokale Dateien. Ohne konfigurierte Credentials bleibt die restliche App vollständig nutzbar.

**Google Drive live auf Ubuntu 26.04.1 LTS (GNOME/Wayland) verifiziert (27.12.2026, #104, Release `v0.3.0` & `crates/aibui-core/tests/drive_live.rs` mit `#[ignore]`):**

- **Manuelle UI- & Seahorse-Abnahme (`v0.3.0`):** Desktop-OAuth2-`credentials.json` (`404 B`, `chmod 600`) in der App importiert, Verbindung über „Mit Google Drive verbinden“ (Loopback + PKCE `S256`) erfolgreich abgeschlossen, Eintrag im echten GNOME Keyring (`service=ai-batch-rusty-ui`, `username=google-drive-oauth-token`) per Seahorse bestätigt, keine Klartext-`token.json` angelegt und ein Google-Docs-Dokument (`4,8 MB` / `5.071.566 B`) nach `~/.local/share/ai-batch-rusty-ui/drive-imports/` exportiert.
- **Schlüsselbund, Refresh & deutsche Fehlertexte (`drive_live.rs`, Keyring-Roundtrip):** `live_ubuntu_secret_service_roundtrip_and_tokio_compat` (`0,12 s`), `credentials.json`-Rechteprüfung (`0600`) & `install_credentials_file`-Kopie (`0600`), `status → disconnect → restore` am echten GNOME Keyring (Token am Testende wiederhergestellt), automatischer Token-Refresh bei lokal abgelaufenem `access_token` (`1,65 s`, `50` Einträge), echter HTTP-401-Refresh-Retry bei ungültigem `access_token` (`1,74 s`, `50` Einträge) sowie reales `invalid_grant` gegen `oauth2.googleapis.com/token` (totes Token entfernt, deutsche Meldung inkl. „Testing“-/„7 Tagen“-Hinweis).
- **Drive-API-v3-Import, Export, Validierung & Gemini-SHA-256-Cache (`0,00 USD` Generierungskosten, anonymisierte Messwerte):**
  - `list_recent_files`: `50` Einträge (`37` PDFs, `11` Google Docs, `0` Slides, `2` Sheets, `0` sonstige) in `895,83 ms`; Namenssuche (`26` Treffer) in `703,78 ms`.
  - PDF-Download (`alt=media`): `application/pdf`, `290.070 B`, `exported=false`, `%PDF-`, SHA-256 `8f40925587af…`, `2,16 s`.
  - Google-Docs-PDF-Export: `application/vnd.google-apps.document` → PDF, `5.071.566 B`, `exported=true`, `%PDF-`, SHA-256 `cb6607711f8c…`, `18,34 s`.
  - Google-Sheets-PDF-Export: `application/vnd.google-apps.spreadsheet` → PDF, `32.981 B`, `exported=true`, `%PDF-`, SHA-256 `17f42c2b3f1f…`, `1,59 s` (*Hinweis:* Im Top-50-Ausschnitt war keine Google-Slides-Datei enthalten; Slides-Export ist offline verifiziert und optional über `AIBUI_DRIVE_LIVE_SLIDES_REF` testbar).
  - Binärdatei per eingefügtem Drive-Link: `.png` (`image/png`, `605.083 B`, `exported=false`, `1,90 s`), Endungsprüfung für Gemini, OpenAI, Claude & Claude-Code-Ausführung jeweils `true`.
  - Reales `HTTP 404` bei nicht existierender Datei-ID liefert die erwartete deutsche Fehlermeldung („nicht gefunden“).
  - **Anbieter-Endungsprüfung & Gemini Files API + SHA-256-Cache (Batch → Live-Chat):** Beide PDFs (`290.070 B` & `5.071.566 B`) bestanden die Endungsprüfung für Gemini, OpenAI und Claude (`OpenAI` & `Claude` vereinbarungsgemäß nur über Endungsprüfung geprüft). Bei Gemini traf der zweite Upload über `GeminiLiveChatProvider` jeweils sofort den über `GeminiProvider` befüllten SHA-256-Cache (identische File-URI): PDF-Download `4,48 s` → `578,75 ms`, Docs-PDF-Export `5,45 s` → `691,76 ms`; anschließendes Remote-Cleanup jeweils `HTTP 200`.
- **Geheimnisschutz:** `0` Treffer für `client_secret`, alte/erneuerte `access_token`, `refresh_token` und `GEMINI_API_KEY` in Test-Logpuffer, App-Logs (`~/.local/share/ai-batch-rusty-ui/logs/`), Produktiv-SQLite und Temp-SQLite.
- **Sonderfälle:** `access_denied` (fehlender Testnutzer im Status „Testing“) und das `10-MB`-Exportlimit bleiben offline verifiziert; für einen Live-Check stehen `AIBUI_DRIVE_LIVE_OVERSIZED_REF` sowie der interaktive Test `AIBUI_DRIVE_LIVE_INTERACTIVE_CONNECT=1` bereit.

**Weiterhin nur simuliert geprüft:** Long Decode über 65.536 Ausgabe-Token, OpenAI Batch (#4), Claude Batch (#5), Google-Drive-Sonderfälle (`access_denied`, `10-MB`-Exportlimit, Slides-Live-Export) und die Kostenschätzung.

Quellen: [Gemini Batch](https://ai.google.dev/gemini-api/docs/batch-api), [Gemini Long Decode](https://ai.google.dev/gemini-api/docs/long-decode), [Gemini Preise](https://aistudio.google.com/docs/pricing), [Gemini Code-Ausführung](https://ai.google.dev/gemini-api/docs/code-execution), [OpenAI Batch](https://developers.openai.com/api/docs/guides/batch), [Claude Batch](https://platform.claude.com/docs/en/build-with-claude/batch-processing), [Claude Files API](https://platform.claude.com/docs/en/build-with-claude/files), [Claude Code-Ausführung](https://platform.claude.com/docs/en/agents-and-tools/tool-use/code-execution-tool).

## Weiterführende Dokumentation

- [`docs/architecture.md`](docs/architecture.md) – Vergleich der GUI- & API-Optionen, ADR-001, ADR-002-Kurzfassung, Ubuntu/Wayland/NVIDIA-Hinweise, Datenmigration, Rust-Kompass für Java-/Scala-Entwickler und Roadmap (M1–M5).
- [`docs/google-pro-account-evaluation.md`](docs/google-pro-account-evaluation.md) – Evaluation & ADR-002 zur Nutzung eines privaten Google-AI-Pro-Accounts (`@gmail.com`) über monatliche Developer-Credits statt Consumer-OAuth (#67).
- [`docs/development.md`](docs/development.md) – Lokales Setup, Konventionen, Teststrategie, CI-Pipeline und Dependabot.

## Ursprung & Verweis

Entstanden als Nachfolge-Architektur zu [longliveenduro/ai-batch-ui#143](https://github.com/longliveenduro/ai-batch-ui/issues/143).
