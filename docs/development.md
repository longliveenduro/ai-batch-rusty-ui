# Entwicklerhandbuch

Dieses Dokument beschreibt die lokale Einrichtung, den Build-Workflow, die Teststrategie und die CI-Pipeline für `ai-batch-rusty-ui`. Architekturentscheidungen stehen in [`architecture.md`](architecture.md).

## 1. Voraussetzungen

### Für `crates/aibui-core` (Fachlogik & Tests)

- **Rust (stable ≥ 1.85):** Falls älter, per `rustup update stable` aktualisieren.
- **Keine** GTK-, WebKit-, `libsqlite3-dev`-, `libdbus-1-dev`- oder `libsecret-1-dev`-Header erforderlich (`rusqlite` nutzt `bundled`, `keyring` nutzt `async-secret-service` + `async-io` + `crypto-rust`).

### Für das Frontend (`apps/desktop`)

- **Node.js ≥ 20** und `npm`.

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

## 2. Workspace-Prinzip (`default-members`)

In der Wurzel-`Cargo.toml` ist `default-members = ["crates/aibui-core"]` gesetzt:

- `cargo test` und `cargo clippy` arbeiten standardmäßig nur auf `aibui-core` – so lassen sich Domänenlogik, Preisregeln, Parser und SQLite-Tests auf jedem Rechner ohne GUI-Abhängigkeiten ausführen.
- `cargo test --workspace` und `cargo clippy --workspace --all-targets -- -D warnings` bauen zusätzlich `apps/desktop/src-tauri` (benötigt `apps/desktop/dist/` und die oben genannten `apt`-Pakete).

## 3. Häufige Befehle

```bash
# Rust-Formatierung, Linting & Unit-Tests (Core)
cargo fmt --all -- --check
cargo clippy -p aibui-core --all-targets -- -D warnings
cargo test -p aibui-core

# Frontend prüfen, bauen oder im Browser testen
cd apps/desktop
npm install
npm run check          # svelte-check + TypeScript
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
- **Provider (ab M2):** Gegen Fakes der Traits `BatchProvider` und `LiveChatProvider` statt echter HTTP-Aufrufe.
- **Geheimnisschutz:** API-Keys, Prompts und Dateiinhalte dürfen niemals geloggt oder in Fehlertexten ausgegeben werden.

## 5. GitHub Actions CI

Der Workflow [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) prüft bei jedem Push auf `main`, jedem Pull Request und auf manuellen Start drei Jobs:

1. **`core`:** `cargo fmt --check`, `cargo clippy -p aibui-core --all-targets -- -D warnings`, `cargo test -p aibui-core`.
2. **`frontend`:** `npm ci`, `npm run check`, `npm run build` in `apps/desktop/`.
3. **`desktop-tauri`:** Installiert die Ubuntu-GTK-/WebKit-Entwicklungspakete, baut das Frontend (`apps/desktop/dist/`) und führt `cargo clippy --workspace --all-targets -- -D warnings` sowie `cargo test --workspace` aus.

## 6. Konventionen

- **Sprache:** Dokumentation, UI-Texte, Fehlermeldungen und Kommentare auf **Deutsch**; Code-Identifier (Typen, Funktionen, Module) auf **Englisch**.
- **Commit-Hygiene:** Konfigurierten Git-Author beibehalten (kein `--reset-author`). Bei KI-Unterstützung `Co-Authored-By:`-Trailer setzen.
