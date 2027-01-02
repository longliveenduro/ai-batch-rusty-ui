# Entwicklerhandbuch

Dieses Dokument beschreibt die lokale Einrichtung, den Build-Workflow, die Teststrategie und die CI-Pipeline für `ai-batch-rusty-ui`. Architekturentscheidungen stehen in [`architecture.md`](architecture.md).

## 1. Voraussetzungen

### Für `crates/aibui-core` (Fachlogik & Tests)

- **Rust (stable ≥ 1.89):** Falls älter, per `rustup update stable` aktualisieren.
- **Keine** GTK-, WebKit-, `libsqlite3-dev`-, `libdbus-1-dev`- oder `libsecret-1-dev`-Header erforderlich (`rusqlite` nutzt `bundled`, der Schlüsselbund nutzt `keyring-core` v1 + `zbus-secret-service-keyring-store` v2 mit `secret-service` 6 / `zbus` 6, `crypto-rust` und `rt-default`).

### Für das Frontend (`apps/desktop`)

- **Node.js ≥ 22** (empfohlen: **24 LTS**) und `npm`.

### Für den vollständigen Tauri-v2-Desktop-Build auf Ubuntu 26.04

Einmalig die System-Entwicklungspakete installieren:

```bash
sudo apt update && sudo apt install \
  build-essential \
  pkg-config \
  libssl-dev \
  patchelf \
  libwebkit2gtk-4.1-dev \
  libgtk-3-dev \
  libsoup-3.0-dev \
  libjavascriptcoregtk-4.1-dev \
  librsvg2-dev \
  libayatana-appindicator3-dev
```

## 2. Workspace-Prinzip (`default-members` & zentrale Abhängigkeiten)

In der Wurzel-`Cargo.toml` ist `default-members = ["crates/aibui-core"]` gesetzt:

- `cargo test` und `cargo clippy` arbeiten standardmäßig nur auf `aibui-core` – so lassen sich Domänenlogik, Preisregeln, Parser und SQLite-Tests auf jedem Rechner ohne GUI-Abhängigkeiten ausführen.
- `cargo test --workspace` und `cargo clippy --workspace --all-targets -- -D warnings` bauen zusätzlich `apps/desktop/src-tauri` (benötigt `apps/desktop/dist/` und die oben genannten `apt`-Pakete).
- Gemeinsame Rust-Crates (genutzt von `aibui-core` und `aibui-desktop`: `async-trait`, `base64`, `jiff`, `serde`, `serde_json`, `tempfile`, `tokio`, `tracing`) werden zentral in `[workspace.dependencies]` der Wurzel-`Cargo.toml` gepflegt und in den Member-Manifesten per `{ workspace = true }` (ggf. mit kratespezifischen `features`, z. B. bei `tokio`) eingebunden.
- Gemeinsame Paket-Metadaten (`version`, `edition`, `rust-version`, `license`, `publish`) liegen zentral in `[workspace.package]` (`publish = false`, da private Desktop-App). Beide Rust-Crates nutzen `version.workspace = true`, und `apps/desktop/src-tauri/tauri.conf.json` lässt `"version"` bewusst weg, damit Tauri v2 automatisch die Workspace-Version erbt.
- **Laufzeitversion (Single Source of Truth aus Git-Tag):** `crates/aibui-core/build.rs` und `apps/desktop/vite.config.ts` leiten die Anwendungsversion nach derselben deterministischen Vorrangregel aus `AIBUI_VERSION` (optionales Override), dem erreichbaren `v*`-Git-Tag (`git describe --tags --match "v[0-9]*" --long`) oder dem jeweiligen Manifest ab:
  - Exakter Release-Tag (`distance == 0`) → Tag-Version (z. B. `0.3.0`, `0.4.0-rc.1`).
  - Commits nach einem Tag (`distance > 0`) → ein per `npm run version:set` höher gesetztes Manifest gewinnt, sonst abgeleitete Dev-Version (z. B. `0.3.0-dev` bzw. `0.4.0-rc.1.dev`).
  - Ohne Git/Tag (Shallow-Clone/Tarball) → Manifest-Version (`[workspace.package].version` bzw. `apps/desktop/package.json`).
  - Rust nutzt zentral `aibui_core::APP_VERSION` (`app_info`, HTTP-`User-Agent`, Logging), das Frontend `__APP_VERSION__` / `APP_VERSION` (Initial-Render vor `app_info` und Browser-Vorschau). Die Seitenleiste zeigt links oben `Ubuntu 26.04 · Wayland · v<Version>`.

## 3. Häufige Befehle

```bash
# Rust-Formatierung, Linting, Unit-Tests & Abhängigkeitsprüfung (Core / Workspace)
cargo fmt --all -- --check
cargo clippy -p aibui-core --lib -- -D warnings # Produktiv-Features ohne [dev-dependencies]
cargo clippy -p aibui-core --all-targets -- -D warnings
cargo test -p aibui-core
cargo deny check       # Advisories, Lizenzen, Bans & Quellen (Teilchecks: advisories/licenses/bans/sources)

# Frontend prüfen, bauen oder im Browser testen
cd apps/desktop
npm install
npm run lint           # ESLint + verbindliche Komplexitätsprüfung (--max-warnings=0 & --check)
npm run lint:report    # Top-8-Komplexitätsbericht (Exit-Code 0; mit `-- --check` verbindlich)
npm run check          # svelte-check + TypeScript
npm run check:tauri-parity # Tauri-v2-Versionsparität zwischen Cargo.lock & package-lock.json
npm run check:version    # Versionsgleichheit & Vererbung prüfen (optional: -- --tag vX.Y.Z [--sync-tag])
npm run version:set -- X.Y.Z # Optional: Cargo.toml ([workspace.package]), package.json & Lockfiles lokal setzen
npm test               # Vitest + @testing-library/svelte (offline)
npm run build          # Production-Build nach apps/desktop/dist/
npm run dev            # Vite-Dev-Server (mit Mock-Fallback außerhalb von Tauri)

# Komplette Desktop-App (benötigt Ubuntu apt-Pakete)
npm run tauri dev
npm run tauri build -- --bundles deb
```

> **Hinweis zu Tauri-v2-Icons:** `tauri_build::build()` erwartet echte RGBA-PNGs (Color Type 6) unter `apps/desktop/src-tauri/icons/` sowie ein bereits gebautes `apps/desktop/dist/` bei Workspace-Cargo-Builds außerhalb von `tauri build`.

## 4. Testkonzept

- **100 % offline & deterministisch:** Keine Tests benötigen Internetzugang, API-Keys oder den laufenden GNOME Keyring.
- **SQLite:** Tests nutzen `JobStore::open_in_memory()`.
- **Secrets:** Tests nutzen `InMemorySecretStore`.
- **Provider & Job-Orchestrierung:** Gegen Fakes der Traits `BatchProvider`, `ProviderFactory`, `JobEventSink` und `LiveChatProvider` statt echter HTTP-Aufrufe (z. B. `tests/gemini_provider.rs`, `tests/job_runner.rs`).
- **Frontend (`apps/desktop/src/**/*.test.ts`):** Vitest + `@testing-library/svelte` (`jsdom`) mit gemeinsamen Mocks für `@tauri-apps/api/core`, `@tauri-apps/api/event`, `@tauri-apps/plugin-dialog` und `@tauri-apps/plugin-notification` in `apps/desktop/src/test/tauriMock.ts` (`npm test`).
- **Tauri-IPC (`apps/desktop/src-tauri/tests/ipc_commands.rs`):** End-to-End-IPC-Tests über `tauri::test` (`MockRuntime`) gegen einen In-Memory-`JobStore`, temporären `ArtifactStore` und Fake-`ProviderFactory` inkl. echter `job-event`-Zustellung über `TauriEventSink`.
- **Geheimnisschutz:** API-Keys, Prompts und Dateiinhalte dürfen niemals geloggt oder in Fehlertexten ausgegeben werden.
- **Opt-in Live-Smoke-Test (Gemini):** [`crates/aibui-core/tests/gemini_live.rs`](../crates/aibui-core/tests/gemini_live.rs) prüft Files API, Batch API (inkl. `code_execution` + PNG-Artefakt), Interactions API (inkl. `/cancel`) und Auto-Naming (`gemini-3.5-flash-lite`) gegen die echte Google-API. Alle vier Tests sind mit `#[ignore]` markiert und laufen in der CI nie mit:
  ```bash
  # API-Key aus dem Ubuntu-Schlüsselbund (ai-batch-rusty-ui / gemini-api-key) oder GEMINI_API_KEY
  cargo test -p aibui-core --test gemini_live -- --ignored --nocapture
  # Optionales anderes Modell (Standard: gemini-helium) und Timeouts:
  AIBUI_LIVE_MODEL=gemini-4-hydrogen AIBUI_LIVE_BATCH_TIMEOUT_SECS=1200 \
    cargo test -p aibui-core --test gemini_live -- --ignored --nocapture
  ```
  > **Hinweis (Snap-Umgebungen):** Wird `secret-tool` aus einer Snap-Shell heraus aufgerufen, leitet `libsecret` Einträge ggf. ins XDG-Secret-Portal (`default.keyring`) statt in den D-Bus-Dienst `org.freedesktop.secrets` (`login.keyring`), den `zbus-secret-service-keyring-store` (`keyring-core`) direkt über D-Bus liest (auch unter `zbus` 6 verifiziert). In diesem Fall `secret-tool` mit `env -u SNAP -u SNAP_NAME -u SNAP_INSTANCE_NAME -u SNAP_COMMON -u SNAP_CONTEXT -u SNAP_COOKIE -u SNAP_DATA -u SNAP_USER_COMMON -u SNAP_USER_DATA` aufrufen (oder den Key über `GEMINI_API_KEY` setzen).
- **Opt-in Live-Smoke-Test (Live-Chat: Gemini, OpenAI, Claude):** [`crates/aibui-core/tests/live_chat_live.rs`](../crates/aibui-core/tests/live_chat_live.rs) prüft SSE-Streaming (Text- & Thinking-Deltas, `usage`/`usage.raw`, `reasoning_tokens`-Trennung, Claude `cache_creation`), PDF-Upload inkl. SHA-256-Cache-Wiederverwendung (Claude Files API GA ohne Beta-Header, inkl. `expires_in_seconds` / Server-`expires_at`), Secret-Maskierung, Stream-Abbruch (`LiveChatRunner::cancel`), Gemini-Folgerunden mit zurückgespiegelten `thought`-Signaturen, Code-Ausführung inkl. PNG-Artefakten (`total_tool_use_tokens`, Claude `code_execution_20260521`-Sandbox-Download, Container-Wiederverwendung inkl. `$OUTPUT_DIR`-Dateirettung, Reset bei ungültiger Container-ID & reale `400`/`404`-Fehlercodes der GA-Files-API), Claude `container_upload` (`.csv`, `.xlsx`, `.docx`, `.pptx`, `cache_control` 1h & Multi-Turn-Container-Reuse) sowie explizites Claude-1h-Prompt-Caching gegen die echten APIs. Alle zwölf Tests tragen `#[ignore]` und laufen in der CI nie mit:
  ```bash
  # API-Keys aus dem Ubuntu-Schlüsselbund (ai-batch-rusty-ui / gemini-api-key,
  # openai-api-key, anthropic-api-key) oder GEMINI_API_KEY / OPENAI_API_KEY / ANTHROPIC_API_KEY
  cargo test -p aibui-core --test live_chat_live -- --ignored --nocapture --test-threads=1
  # Einzelnen Provider filtern und Modelle/Timeout optional überschreiben:
  AIBUI_LIVE_GEMINI_MODEL=gemini-helium \
    AIBUI_LIVE_OPENAI_MODEL=gpt-6-luna \
    AIBUI_LIVE_CLAUDE_MODEL=claude-haiku-5-5 \
    AIBUI_LIVE_STREAM_TIMEOUT_SECS=120 \
    cargo test -p aibui-core --test live_chat_live claude -- --ignored --nocapture --test-threads=1
  ```
- **Opt-in Live-Smoke-Test (Google Drive):** [`crates/aibui-core/tests/drive_live.rs`](../crates/aibui-core/tests/drive_live.rs) prüft `credentials.json` (`0600`, Installation), GNOME-Keyring-Roundtrip (`status → disconnect → restore` inkl. RAII-Wiederherstellung des aktiven Tokens), automatischen Token-Refresh, echten HTTP-401-Refresh-Retry, reales `invalid_grant`, Drive-Liste/-Suche, PDF-Download, Workspace-PDF-Exporte (Docs/Slides/Sheets), Binär-Link-Import inkl. Anbieter-Endungsprüfung (Gemini/OpenAI/Claude), reales HTTP 404, Gemini-Files-API-Upload + SHA-256-Cache-Treffer (Batch → Live-Chat inkl. Remote-Cleanup) sowie Secret-Leckfreiheit (Logs & SQLite). Alle drei Tests tragen `#[ignore]` und geben ausschließlich anonymisierte Metriken aus (keine Dateinamen, Drive-IDs oder Tokens):
  ```bash
  # Mit eingerichtetem credentials.json (0600), aktivem Drive-Token & Gemini-Key im GNOME Keyring:
  cargo test -p aibui-core --test drive_live -- --ignored --nocapture --test-threads=1
  # Optionale Umgebungsvariablen:
  # - AIBUI_DRIVE_CREDENTIALS_FILE (Standard: AppPaths::resolve().credentials_file)
  # - AIBUI_DRIVE_LIVE_PDF_REF / _DOC_REF / _SLIDES_REF / _SHEETS_REF / _BINARY_REF
  # - AIBUI_DRIVE_LIVE_OVERSIZED_REF (>10-MB-Exportlimit live prüfen)
  # - AIBUI_DRIVE_LIVE_INTERACTIVE_CONNECT=1 (interaktiver Browser-OAuth2-Flow)
  ```

## 5. Qualitäts- und Komplexitätsgrenzen

Analog `ai-batch-ui/tests/test_complexity.py` werden produktive Rust-Quelltexte in `crates/aibui-core/src` und `apps/desktop/src-tauri/src` automatisch auf geringe Komplexität geprüft (`#[cfg(test)]`-Module und Testfunktionen werden ausgeschlossen):

1. **Clippy-Grenzwerte (`clippy.toml` + `[workspace.lints.clippy]` in `Cargo.toml`):**
   - `cognitive-complexity-threshold = 15`
   - `too-many-lines-threshold = 100`
   - `too-many-arguments-threshold = 7`
2. **Zyklomatische Komplexität (`crates/aibui-core/tests/complexity.rs`, Parser: `syn` v3):**
   - Einzelne Funktion/Methode: höchstens **7** (`MAX_BLOCK_CC`)
   - Gesamtdurchschnitt über alle produktiven Funktionen: höchstens **2,04** (`MAX_AVERAGE_CC`)
   - Moduldurchschnitt je Quelldatei mit Funktionen: höchstens **3,36** (`MAX_MODULE_AVERAGE_CC`)
   - `?` (`Expr::Try`) wird analog zu Exceptions in Python/Radon bewusst nicht als Verzweigung gezählt.

```bash
# Komplexitätsgrenzen prüfen und Top-8-Bericht anzeigen
cargo test -p aibui-core --test complexity -- --nocapture
```

Analog dazu prüft **ESLint 9** (Flat Config in `apps/desktop/eslint.config.js` mit `typescript-eslint` und `eslint-plugin-svelte`) produktiven TypeScript- und Svelte-5-Code unter `apps/desktop/src/**/*.{ts,svelte}` (`*.test.ts` und `src/test/**` sind analog `#[cfg(test)]` ausgenommen):

- Zyklomatische Komplexität (`complexity`): höchstens **7** (`maxComplexity`)
- Verschachtelungstiefe (`max-depth`): höchstens **2** (`maxDepth`)
- Funktionslänge (`max-lines-per-function`, ohne Leerzeilen/Kommentare): höchstens **40** (`maxLinesPerFunction`)
- Gesamtdurchschnitt CC (`complexity-report.mjs --check`): höchstens **1,97** (`maxAverageCc`)
- Moduldurchschnitt CC je Quelldatei (`complexity-report.mjs --check`): höchstens **3,6** (`maxModuleAverageCc`)

```bash
# Frontend-Linting inkl. Durchschnitts-/Modulgrenzen und Top-8-Komplexitätsbericht
cd apps/desktop
npm run lint
npm run lint:report
npm run lint:report -- --check
```

Die Grenzwerte werden in `FRONTEND_COMPLEXITY_LIMITS` (`apps/desktop/eslint.config.js`) als einzige Quelle gepflegt und von `apps/desktop/scripts/complexity-report.mjs` direkt wiederverwendet. `npm run lint` führt neben `eslint --max-warnings=0 .` auch `node ./scripts/complexity-report.mjs --check` aus und bricht bei jeder Grenzwertverletzung mit Exit-Code ≠ 0 ab. `npm run lint:report` bleibt ohne `--check` im reinen Berichtsmodus (Exit-Code 0), damit die CI den Bericht auch bei Fehlern in die Job-Summary schreiben kann.

## 6. GitHub Actions CI

Der Workflow [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) prüft bei jedem Push auf `main`, jedem Pull Request und auf manuellen Start vier Jobs:

1. **`core`:** `cargo fmt --check`, `cargo clippy -p aibui-core --lib -- -D warnings` (Produktiv-Features ohne `[dev-dependencies]`), `cargo clippy -p aibui-core --all-targets -- -D warnings`, `cargo test -p aibui-core` sowie einen Komplexitätsbericht in der Job-Summary.
2. **`frontend`:** `npm ci`, `npm run check:tauri-parity` (Tauri-v2-Versionsparität zwischen `Cargo.lock` und `apps/desktop/package-lock.json`), `npm run check:version` (SemVer-Gleichheit zwischen Root-`Cargo.toml` `[workspace.package]` und `apps/desktop/package.json` sowie Vererbungsinvarianten für Member-Crates und `tauri.conf.json`), `npm run lint` (ESLint + `complexity-report.mjs --check`), `npm run check`, `npm test`, `npm run build` in `apps/desktop/` sowie einen Frontend-Komplexitätsbericht (`npm run lint:report`) in der Job-Summary.
3. **`desktop-tauri`:** Installiert die Ubuntu-GTK-/WebKit-Entwicklungspakete, baut das Frontend (`apps/desktop/dist/`) und führt `cargo clippy --workspace --lib --bins -- -D warnings` (ohne `[dev-dependencies]`), `cargo check --manifest-path apps/desktop/src-tauri/Cargo.toml --no-default-features` (analog `tauri dev`), `cargo clippy --workspace --all-targets -- -D warnings` sowie `cargo test --workspace` aus.
4. **`cargo-deny`:** Prüft die Rust-Abhängigkeiten über `EmbarkStudios/cargo-deny-action@v2` gegen [`deny.toml`](../deny.toml) (RustSec-Advisories inkl. `yanked`/`unmaintained`/`unsound`, Lizenzen, Bans/Wildcards/Doppelungen und erlaubte Quellen).

Alle eingesetzten Actions sind Node-24-kompatibel (`actions/checkout@v7`, `actions/setup-node@v7`, `Swatinem/rust-cache@v2`, `EmbarkStudios/cargo-deny-action@v2` per Docker) und laufen auf `ubuntu-latest` (Ubuntu 26.04.1 LTS) ohne Node-20-Deprecation-Warnungen.

### 6.1 Release-Pipeline (`.github/workflows/release.yml`)

Der Workflow [`.github/workflows/release.yml`](../.github/workflows/release.yml) baut und verifiziert das einzelne Ubuntu-26.04-`.deb`-Paket auf `ubuntu-26.04`:

- **Auslöser:**
  - `push` auf Versions-Tags `v*` (baut, prüft und veröffentlicht das GitHub Release direkt; Tags mit `-`, z. B. `v0.1.0-rc.1`, werden automatisch als Pre-Release markiert).
  - `pull_request` mit `paths:`-Filter auf Release-Workflow, Root-`Cargo.toml`, `tauri.conf.json`, Member-`Cargo.toml`-Manifeste, `package.json` und `check-release-version.mjs` (baut und prüft ohne Release-Veröffentlichung).
  - `workflow_dispatch` als Dry-Run mit optionalem Input `verify_install` (Standard: `true`; erzeugt Workflow-Artefakt ohne GitHub Release).
- **Ablauf (`build-deb`):**
  1. `npm run check:version` prüft SemVer-Gleichheit zwischen Root-`Cargo.toml` (`[workspace.package]`) und `apps/desktop/package.json` sowie die Vererbung (`version.workspace = true` in beiden Member-Crates, kein `"version"`-Feld in `tauri.conf.json`). Bei `v*`-Tags übernimmt `--sync-tag` die gültige SemVer-Version des Git-Tags beim Build automatisch in beide Manifeste sowie die zugehörigen Lockfiles (`apps/desktop/package-lock.json`, Workspace-Einträge in `Cargo.lock`) und schreibt eine übersichtliche Job-Summary.
  2. Installiert die Ubuntu-26.04-Systempakete (inkl. `desktop-file-utils`), richtet Node 24 und Rust stable ein, prüft `npm run check:tauri-parity` und baut `npm run tauri build -- --bundles deb`. Außerhalb von `pull_request`-Events werden optionale Repository-Secrets (`AIBUI_DRIVE_CLIENT_ID`, `AIBUI_DRIVE_CLIENT_SECRET`, optional `AIBUI_DRIVE_PROJECT_ID`) als Build-Time-Env-Variablen in `crates/aibui-core/build.rs` eingebettet (PR-Builds und das Git-Repository bleiben frei von Secrets; die Job-Summary loggt nur `ja`/`nein`).
  3. Normalisiert das erzeugte `.deb` (Tauri verwendet standardmäßig `productName` mit Leerzeichen) zu `ai-batch-rusty-ui_<version>_amd64.deb`, prüft `Package`/`Version` per `dpkg-deb -f` und erstellt `SHA256SUMS.txt` inkl. `sha256sum -c`.
  4. Führt `dpkg-deb -I`/`-c`, `apt-get install`, `ldd`-Prüfung, `desktop-file-validate` und `apt-get remove` aus (bei `verify_install=false`: Entpacken per `dpkg-deb -x` + `apt-get --simulate install`).
  5. Lädt `.deb` und `SHA256SUMS.txt` über `actions/upload-artifact@v7` hoch.
- **Veröffentlichung (`publish-release`, nur bei `push` auf `refs/tags/v*`):** Lädt die Artefakte per `actions/download-artifact@v8`, verifiziert `SHA256SUMS.txt` erneut und veröffentlicht das Release mit `softprops/action-gh-release@v3` (`generate_release_notes: true`, `fail_on_unmatched_files: true`).

#### Warum ist „GitHub Release veröffentlichen“ übersprungen (skipped)?

Das ist beabsichtigt (#94). Der Job `publish-release` läuft nur, wenn das Event ein `push` ist **und** die Ref mit `refs/tags/v` beginnt:

| Auslöser | `build-deb` | `publish-release` |
| --- | --- | --- |
| Push eines `v*`-Tags | läuft | läuft, Release wird veröffentlicht |
| Pull Request (passende Pfade) | läuft | übersprungen |
| `workflow_dispatch` (auch wenn als Ref ein Tag gewählt ist) | läuft (Dry-Run) | übersprungen |

In den beiden letzten Fällen liegt das `.deb` nur als Workflow-Artefakt vor (14 Tage).

**Release veröffentlichen:** Das Tag gibt die Version vor — ein vorheriges Anpassen der Manifeste im Git ist nicht erforderlich:

1. **Empfohlen (GitHub-UI):** Auf GitHub **Releases → Draft a new release** öffnen, ein neues SemVer-Tag wie `v0.2.0` (oder `v0.2.0-rc.1` für Pre-Release) auf `main` anlegen und veröffentlichen. Die Release-Pipeline übernimmt die Tag-Version automatisch beim Build, prüft das `.deb` und hängt `.deb` sowie `SHA256SUMS.txt` direkt an das Release an.
2. **Alternativ per CLI:**

   ```bash
   git switch main && git pull --ff-only
   git tag -a v0.2.0 -m "Release v0.2.0"
   git push origin v0.2.0
   ```

Falls die Manifest-Versionen im Repository bewusst lokal nachgezogen werden sollen, steht dafür `cd apps/desktop && npm run version:set -- 0.2.0` bereit.

## 7. Automatische Abhängigkeits-Updates (Dependabot)

Die Konfiguration in [`.github/dependabot.yml`](../.github/dependabot.yml) deckt alle drei Ökosysteme des Repositories ab:

- **`cargo` (`/`):** Überwacht den gesamten Cargo-Workspace inkl. Root-`Cargo.toml`, `crates/aibui-core/Cargo.toml`, `apps/desktop/src-tauri/Cargo.toml` und der gemeinsamen `Cargo.lock`. Gemeinsame Crates werden zentral in `[workspace.dependencies]` der Root-`Cargo.toml` gepflegt, sodass Dependabot-Updates für geteilte Abhängigkeiten nie zu Versionsdrift zwischen `aibui-core` und `aibui-desktop` führen. Dependabot nutzt für Cargo standardmäßig `increase-if-necessary` (kompatible Minor-/Patch-Updates aktualisieren nur `Cargo.lock`, inkompatible/Major-Updates auch `Cargo.toml`) und führt `cargo update` ohne GTK-/WebKit-Systemheader aus (mit aktueller Rust-2024-Toolchain).
- **`npm` (`/apps/desktop`):** Prüft `apps/desktop/package.json` und `apps/desktop/package-lock.json`.
- **`github-actions` (`/`):** Hält die Workflows unter `.github/workflows/` aktuell.

### Taktung, Gruppierung & Cooldown

- **Zeitplan:** Wöchentlich (Montag, 07:00 `Europe/Berlin`), `open-pull-requests-limit: 5`, Commit-Präfixe `chore` (`include: scope`) bzw. `chore(ci)`.
- **Gruppierung:** Reguläre Minor- und Patch-Updates werden je Ökosystem gebündelt (`rust-minor-patch`, `frontend-minor-patch`, `github-actions-minor-patch`). Major-Updates kommen einzeln als eigener PR zur bewussten Prüfung.
- **Cooldown:** Für reguläre Versions-Updates gilt ein `cooldown` von **7 Tagen**, damit fehlerhafte oder kompromittierte Neuveröffentlichungen nicht sofort als PR landen.

### Tauri-v2-Versionskopplung

> **Wichtiger Hinweis:** `tauri`, `tauri-build` und `tauri-plugin-*` (`tauri-rust`) sowie `@tauri-apps/*` (`tauri-frontend`) laufen bewusst in eigenen Gruppen und sind aus den allgemeinen Sammelgruppen ausgeschlossen (`exclude-patterns`). Die Versionsparität wird automatisch per `npm run check:tauri-parity` ([`apps/desktop/scripts/check-tauri-parity.mjs`](../apps/desktop/scripts/check-tauri-parity.mjs)) im CI-Job `frontend` geprüft: `tauri` und `@tauri-apps/api` müssen in `Major.Minor` übereinstimmen, und jedes verwendete `@tauri-apps/plugin-*` muss exakt versionsgleich mit seinem `tauri-plugin-*`-Crate in `Cargo.lock` sein (transitive reine Rust-Plugins wie `tauri-plugin-fs` ohne npm-Gegenstück lösen keinen Fehlalarm aus). Inkompatible getrennte Dependabot-PRs aus `tauri-rust` und `tauri-frontend` schlagen daher gezielt in der CI fehl — passende PRs idealerweise gemeinsam prüfen, aktualisieren und zusammenführen.

### Sicherheit (Dependabot Alerts, Security Updates & `cargo-deny`)

Auf dem GitHub-Repository greifen zwei sich ergänzende Prüfmechanismen:

- **Dependabot Alerts & Security Updates:** Überwachen `Cargo.lock` und `package-lock.json` laufend auf bekannte Sicherheitslücken (CVE/GHSA/RustSec) und öffnen sofort Sicherheits-PRs (ohne den 7-Tage-Cooldown), die ebenfalls vollständig die Offline-CI durchlaufen.
- **`cargo-deny` ([`deny.toml`](../deny.toml) & CI-Job `cargo-deny`):** Ergänzt Dependabot Alerts als verbindliches CI-Gate für den Rust-Workspace (`x86_64-unknown-linux-gnu`) um Prüfungen, die Dependabot nicht abdeckt: zurückgezogene (`yanked`), ungewartete (`unmaintained`) und unsichere (`unsound`) Crates laut RustSec, eine explizite Lizenz-Allowlist passend zu `MIT` (mit gezielter Exception `CDLA-Permissive-2.0` ausschließlich für `webpki-roots`), Verbot von Wildcard-Versionen (`*`, mit erlaubten internen Pfad-Abhängigkeiten wegen `publish = false`), Sichtbarmachung doppelter Crate-Versionen (`multiple-versions = "warn"`) sowie Beschränkung auf `crates.io`. `[advisories].ignore` in `deny.toml` enthält aktuell drei temporäre Ausnahmen für transitive `zbus`-5-Abhängigkeiten aus `tauri-plugin-notification@2.8.1` (`RUSTSEC-2026-0370`, `RUSTSEC-2026-0371`, `RUSTSEC-2026-0372`); alle Ausnahmen werden auf Deutsch kommentiert und über eigene Folgetickets abgebaut.

**Lokale Ausführung:**

```bash
# Einmalige Installation (offizielles Release-Binary aus EmbarkStudios/cargo-deny
# oder aus crates.io kompilieren):
cargo install --locked cargo-deny

# Alle Prüfungen oder gezielte Teilprüfungen ausführen:
cargo deny check
cargo deny --all-features check
cargo deny check advisories licenses bans sources
```

## 8. Konventionen

- **Sprache:** Dokumentation, UI-Texte, Fehlermeldungen und Kommentare auf **Deutsch**; Code-Identifier (Typen, Funktionen, Module) auf **Englisch**.
- **Commit-Hygiene:** Konfigurierten Git-Author beibehalten (kein `--reset-author`). Bei KI-Unterstützung `Co-Authored-By:`-Trailer setzen.
