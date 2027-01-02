# Architektur-Evaluierung & Entscheidung (ADR-001)

> **Kontext:** Lösungskonzept für [longliveenduro/ai-batch-ui#143](https://github.com/longliveenduro/ai-batch-ui/issues/143) („Entwicklung eines Clones in Rust“).
> **Zielplattform:** Ubuntu 26.04 LTS (GNOME, Wayland) – Einzelinstallation ohne getrenntes Front- und Backend.
> **Zielgruppe:** Java-/Scala-Entwickler mit etwas Python-Erfahrung, neu in Rust.

---

## 1. Anforderungen & Einordnung der Ausgangslage

Aus Issue #143 und den Rückfragen ergeben sich folgende feste Rahmenbedingungen:

1. **Deployment:** Reine Ubuntu-26.04-Desktop-App (Wayland). Möglichst einfaches Deployment als einzelnes Paket (`.deb`) – **kein** separat zu startendes Front- und Backend.
2. **Modelle:** Ausschließlich Online-APIs von **Google (Gemini)**, **Anthropic (Claude)** und **OpenAI**. Keine lokalen Modelle.
3. **UI/UX:** Chat-/Prompt-Antwort-Qualität auf Niveau moderner LLM-Weboberflächen (GFM-Markdown, Tabellen, Syntax-Highlighting, Code-Boxen mit **Copy-Button**, perspektivisch Mermaid-Diagramme, LaTeX/KaTeX, Inline-Bilder sowie Artefakte wie PDF- oder Office-Dokumente).
4. **Funktionsumfang:**
   - Alle Batch-Funktionen aus `ai-batch-ui` (**Gemini Batch**, **Gemini Hintergrund / Long Decode**, **OpenAI Batch**, **Claude Message Batches**)
   - **Optionaler Live-/Streaming-Chat** architektonisch von Anfang an mitgedacht (`LiveChatProvider`)
   - **Google Drive** bewusst erst in einem späteren Meilenstein (M5)
5. **Migration & Sicherheit:** Bestehende `conf/prices.toml` und `data/batch_jobs.json` bleiben importierbar bzw. kompatibel; intern Ablage in **SQLite** und Speicherung der API-Keys im **Ubuntu-Schlüsselbund (Secret Service / GNOME Keyring)**.

### Korrektur gegenüber dem verlinkten Gemini-Chat (Google Doc)

Die im Issue verlinkte Konversation (*„Python-Streamlit zu Rust Migrieren“*) betrachtete eine allgemeine **Live-Chat-App** und empfahl dafür Multi-Provider-Crates wie `genai` oder `rig-core`. Eine Analyse des realen Codes von `longliveenduro/ai-batch-ui` zeigt jedoch einen deutlich spezialisierteren API-Umfang:

| Fähigkeit in `ai-batch-ui` | Abdeckung durch generische Crates (`genai` / `rig-core`) |
|---|---|
| Gemini Batch API (`generateContent` asynchron, 50 % Rabatt) | Nicht oder nur unvollständig abgedeckt |
| Gemini Interactions API (Hintergrund-Modus, **Long Decode** bis 1.048.576 Token) | Nicht abgedeckt |
| Gemini Files API + Code-Execution-Bilder (Base64 → Artefakte) | Nicht abgedeckt |
| OpenAI Batch API (JSONL-Upload, `/v1/responses`, File-TTL) | Nicht abgedeckt |
| Claude Message Batches API + Files API (inzwischen GA) + explizites 1h-Prompt-Caching + Sandbox-Artefakte | Nicht abgedeckt |
| Stabiles Prefix-Layout (`[System] [Dateien in fester Reihenfolge] [Prompt]`) | Nur indirekt kontrollierbar |
| IPv4-first-Connect-Fallback & explizite Phasen-Timeouts | Erfordert direkten Zugriff auf den HTTP-Client |

**Entscheidung für die API-Schicht:** Statt einer abstrakten Wrapper-Crate nutzen wir ab Meilenstein M2 einen **eigenen, schlanken HTTP-Layer auf `reqwest` + `serde`** hinter den Traits `BatchProvider` und `LiveChatProvider` in `crates/aibui-core`. Damit sind wir unabhängig von Release-Zyklen Dritter, behalten volle Kontrolle über Roh-`usage`-Daten (Cache-Schreib-Token, Tool-Use-Token, Thinking-Token), IPv4-first-Auflösung und exakte Timeouts.

---

## 2. Vergleich der GUI-Optionen

Alle vier Optionen werden in Kombination mit derselben GUI-freien Rust-Fachlogik (`crates/aibui-core`) bewertet:

| Option | Stack | Deployment (Ubuntu 26.04) | Markdown, Code-Copy, Diagramme & Artefakte | Lernkurve (Java/Scala → Rust) | Hauptnachteil |
|---|---|---|---|---|---|
| **A. Tauri v2 + Svelte 5** *(gewählt)* | Rust-Core + TypeScript/Svelte 5 im System-WebView (`libwebkit2gtk-4.1`) | **1 `.deb`-Paket** (~10–20 MB), 1 Prozess, Assets eingebettet | **Exzellent:** GFM-Tabellen, `highlight.js`/Shiki + Copy-Button, KaTeX, Mermaid, PDF/Bild-Vorschau, `xdg-open` für Office-Docs | **Gering–Mittel:** Rust bleibt im sauberen Core; klare Grenze via IPC-Commands | Zweite Toolchain (Node/TS) + WebKitGTK-NVIDIA-Workaround nötig |
| **B. Dioxus Desktop** | 100 % Rust (RSX + Signals) im System-WebView (`libwebkit2gtk-4.1`) | **1 `.deb`-Paket** über `dx bundle`, 1 Prozess | **Sehr gut:** `pulldown-cmark` → HTML/CSS, JS-Hooks für Copy/Mermaid/KaTeX möglich | **Mittel:** Kein Node-Build, aber Rust-Ownership trifft direkt auf UI-State/Async | Kleineres UI-Ökosystem als TS/Svelte; gleicher WebKitGTK-Workaround |
| **C. GTK4-rs + Libadwaita + WebKitGTK 6** | 100 % Rust, natives GNOME-UI + eingebettetes WebView für Antworten | **1 `.deb`-Paket**, sehr klein, natives GNOME-/Wayland-Gefühl | **Sehr gut** im WebView-Antwortbereich; native XDG-Portal-Dateidialoge | **Hoch:** GObject-Vererbung, Subclassing & Makros in Rust sind sperrig | Hoher Boilerplate-Anteil, stark auf GNOME/Linux festgelegt |
| **D. Iced oder egui (eframe)** | 100 % Rust, GPU-Rendering (`wgpu`/`winit`), kein WebView | **1 Single-Binary / `.deb`**, nativ auf Wayland ohne WebKit-Quirks | **Eingeschränkt:** Tabellen, Selektion, Mermaid, LaTeX & Rich-Previews bedeuten viel Eigenbau | **Iced:** Elm-Architektur (Scala-nah) / **egui:** Streamlit-nah | Optisch & funktional weiter entfernt von modernen LLM-Weboberflächen |

---

## 3. ADR-001: Gewählte Architektur

### Entscheidung

Wir setzen auf einen **Cargo-Workspace** mit **Option A (Tauri v2 + Svelte 5 / TypeScript)**:

```mermaid
flowchart LR
    subgraph Desktop["Einzelnes .deb-Paket / 1 Prozess (Ubuntu 26.04 Wayland)"]
        UI["Svelte 5 + TypeScript UI\n(marked, highlight.js, DOMPurify\nspäter: Mermaid, KaTeX)"]
        IPC["Tauri v2 IPC\n(typisiert via serde JSON)"]
        Host["apps/desktop/src-tauri\n(Wayland-Quirk, AppState,\nJob-Commands & job-event)"]
        Core["crates/aibui-core (100 % Rust)\nprovider | models | pricefile | pricing\nrecords | legacy_import | storage | secrets"]
    end

    SQLite[("SQLite (bundled)\nXDG data dir")]
    Keyring[("GNOME Keyring /\nSecret Service")]
    Prices[("conf/prices.toml")]
    APIs["Gemini / OpenAI / Claude\nHTTPS APIs"]

    UI <--> IPC <--> Host --> Core
    Core --> SQLite
    Core --> Keyring
    Core --> Prices
    Core -. "M2/M4 (reqwest)" .-> APIs
```

### Begründung

1. **Bestes Ergebnis für Anforderung #3 (LLM-Weboberflächen-UX):** Mit `marked`, `highlight.js` und `DOMPurify` (sowie `mermaid` und `katex` in M3) entsteht sofort ein sauberes, selektierbares, kopierbares Antwort-Layout inkl. Artefakt-Karten.
2. **Erfüllt Anforderung #1 (Deployment):** Tauri v2 bündelt Frontend-Assets und Rust-Binary in **ein einziges `.deb`-Paket**. Beim Start läuft genau ein Desktop-Prozess ohne lokalen Webserver auf Port 8501.
3. **Optimale Lernkurve:** Die gesamte Domänen- und Provider-Logik wohnt GUI-frei in `crates/aibui-core` und ist per `cargo test` komplett offline (ohne GTK-/WebKit-Header) testbar.
4. **Svelte 5 statt React:** Deutlich weniger Boilerplate, sehr kompakte Komponenten und erstklassige Reaktivität (`$state`, `$derived`, `$effect`).

### Bewusst akzeptierte Nachteile & Gegenmaßnahmen

- **Zweite Toolchain (Node.js/npm):** Nur zum Bauen nötig; Endnutzer installieren lediglich das `.deb`-Paket ohne Node-Abhängigkeit.
- **WebKitGTK auf Wayland + NVIDIA:** Siehe Abschnitt 4.

### ADR-002: Nutzung eines privaten Google-AI-Pro-Accounts (#67)

- **Entscheidung (25.12.2026):** `ai-batch-rusty-ui` bleibt für Google Gemini bei der bestehenden **API-Key-Authentifizierung** (`x-goog-api-key` im GNOME Keyring via `SecretStore`). Ein direkter Consumer-OAuth-Login (Gemini CLI / Code Assist / `cloudcode-pa.googleapis.com`), Web-Cookies oder ein lokaler CLI-Wrapper werden wegen ToS-Verstoßrisiko (`TOS_VIOLATION`) und fehlender API-Parität (Batch API, Long Decode, Files API, `usage.raw`) abgelehnt; offizielles Gemini-GCP-OAuth2 greift nicht auf das Consumer-Abo zu und bringt keinen Mehrwert gegenüber dem API-Key.
- **Empfohlener Weg:** Ein privates Google-AI-Pro-Abo (`@gmail.com`) lässt sich indirekt und ToS-konform über die enthaltenen monatlichen **\$10-USD-Developer-Credits** in Google AI Studio (Prepay-Billing) mit dem normalen Gemini-API-Key nutzen. Ein kompakter Hinweis erscheint direkt in `SettingsPanel.svelte` bei ausgewähltem Anbieter *Gemini*.
- **Details & Quellen:** Siehe [`docs/google-pro-account-evaluation.md`](google-pro-account-evaluation.md). OAuth2 bleibt für M5 ([#9](https://github.com/longliveenduro/ai-batch-rusty-ui/issues/9), Google Drive) reserviert.

---

## 4. Ubuntu 26.04, Wayland & NVIDIA-Besonderheiten

Auf Ubuntu 26.04 mit GNOME/Wayland und proprietären NVIDIA-Treibern kann WebKitGTK 4.1 mit aktiviertem DMA-BUF-Renderer weiße Fenster, Flackern oder `Error 71 (Protocol error) dispatching to Wayland display` auslösen.

**Lösung direkt in `apps/desktop/src-tauri/src/main.rs`:**
Vor der Initialisierung von Tauri bzw. bevor Threads gestartet werden, setzt die Anwendung unter Linux automatisch `WEBKIT_DISABLE_DMABUF_RENDERER=1`, **sofern**:
- eine Wayland-Sitzung erkannt wird (`WAYLAND_DISPLAY` oder `XDG_SESSION_TYPE=wayland`), **und**
- der Nutzer `WEBKIT_DISABLE_DMABUF_RENDERER` nicht bereits manuell gesetzt hat (z. B. auf `0` zum expliziten Testen).

In Rust 2024 ist `std::env::set_var` aus Threadsicherheitsgründen `unsafe`. Da der Aufruf ganz zu Beginn von `main()` erfolgt (noch single-threaded), ist er sauber dokumentiert und für Endnutzer unsichtbar.

### Pfade, Schlüsselbund & Datumsbibliothek auf Ubuntu

- **XDG-Pfade (`directories::ProjectDirs`):**
  - Konfiguration (inkl. optionaler `prices.toml`): `~/.config/ai-batch-rusty-ui/`
  - Daten (SQLite-DB, Artefakte, Logs): `~/.local/share/ai-batch-rusty-ui/`
  - Überschreibbar über Umgebungsvariable `AI_BATCH_RUSTY_UI_HOME` (entspricht `AI_BATCH_UI_HOME` in `ai-batch-ui`).
- **API-Keys (`keyring-core` v1 + `zbus-secret-service-keyring-store` v2 mit `secret-service` 6 / `zbus` 6, `crypto-rust` und `rt-default`):**
  - Direkter modularer `keyring`-v4-Stack (statt des `keyring`-v4-Wrappers, der weiterhin `zbus` 5 einbindet) mit Pure-Rust-D-Bus-Anbindung an den Ubuntu Secret Service (GNOME Keyring) ohne `libsecret-1-dev`- oder `libdbus-1-dev`-Build-Abhängigkeit.
  - Lesender Fallback auf Umgebungsvariablen: `GEMINI_API_KEY`, `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`.
  - API-Keys werden niemals geloggt oder in SQLite gespeichert.
- **Datum & Zeit (`jiff` v1 mit `features = ["serde"]` statt `chrono` / `time`):**
  - Löst das seit 14.09.2026 als `unmaintained` markierte `chrono` (`RUSTSEC-2026-0543`) ab; `jiff` ist die RustSec-Erstempfehlung und bietet eine stabile `1.x`-SemVer-API (relevant, weil `aibui-core` Datums- und Zeitstempeltypen öffentlich exponiert), während `time` weiterhin auf `0.3.x` steht.
  - Auf Linux liest `jiff` `/etc/localtime` und `/usr/share/zoneinfo` (TZif) direkt in reinem Rust — `ZonedDateTime::now()` ist in Tokio-/Tauri-Multi-Thread-Prozessen thread-sicher, unfehlbar und DST-korrekt (bei `time` nutzt `local-offset` `libc::localtime_r`/`tzset` mit Single-Thread-Wächter und fehlbarem `OffsetDateTime::now_local()`).
  - 1:1-Serde-Kompatibilität ohne Zusatz-Wrapper (`civil::Date` als `"YYYY-MM-DD"`, `Timestamp` als RFC 3339 `"…Z"`), `java.time`/Temporal-nahe API und minimaler Linux-Abhängigkeitsfußabdruck (`jiff` + `jiff-core`, `Unlicense OR MIT`).
- **`.deb`-Packaging:**
  - Tauri v2 erzeugt unter `target/release/bundle/deb/` das installierbare Paket mit `mainBinaryName = "ai-batch-rusty-ui"` (`/usr/bin/ai-batch-rusty-ui`, passend zu `Package: ai-batch-rusty-ui`, `Exec`, `StartupWMClass` und `Icon`) sowie `Category: Utility`, `Homepage` und `Maintainer`.
  - **Ubuntu 24.04+/26.04 (`t64`):** `depends` wird bewusst nicht manuell überschrieben; `tauri-cli` trägt `libwebkit2gtk-4.1-0, libgtk-3-0` ein, und auf Ubuntu 26.04 erfüllt `libgtk-3-0t64` die Abhängigkeit über `Provides: libgtk-3-0`. Ergänzend empfiehlt das Paket per `recommends` `xdg-utils`, `gnome-keyring` und `xdg-desktop-portal`.
  - **Release-Artefakte (`.github/workflows/release.yml`):** Der Dateiname wird auf `ai-batch-rusty-ui_<version>_amd64.deb` (ohne Leerzeichen) normalisiert und zusammen mit `SHA256SUMS.txt` an das GitHub Release angehängt.

---

## 5. API-, Domain- & Daten-Design

### Provider-Traits (`crates/aibui-core/src/provider.rs`)

- **`BatchProvider`:** Vereinheitlicht Upload, Start, Statusabruf und Abbruch für Gemini (Batch & Hintergrund/Long Decode), OpenAI (Batch) und Claude (Message Batches).
- **`LiveChatProvider`:** Definiert bereits die Schnittstelle für künftige Streaming-Antworten (`send_message_stream`), ohne dass die Batch-Implementierung verkompliziert wird.
- **Stabiles Prompt-Prefix:** Jeder Provider baut Anfragen strikt in der Reihenfolge `[Systemanweisung] [Dateien in fester Reihenfolge] [Prompt]`, um implizites und explizites Prompt-Caching zu maximieren.
- **Kein Tab-Wechsel-Abbruch:** Anders als in Streamlit laufen Starts und Polling-Schleifen über den GUI-freien `JobRunner` in `crates/aibui-core/src/jobs/` als entkoppelte `tokio`-Tasks im Tauri-Host; UI-Updates erfolgen über Tauri-Events (`job-event`).
- **Netzwerk-Robustheit:** Ab M2 feste Phasen-Timeouts (`connect`, `read`, `overall`) sowie optionales IPv4-first-Connect-Verhalten für `.googleapis.com`, `.openai.com` und `.anthropic.com` (wie in `ai-batch-ui`).

### Datenkompatibilität & Migration

| Quelle (`ai-batch-ui`) | Ziel (`ai-batch-rusty-ui`) | Status |
|---|---|---|
| `conf/prices.toml` | Identisches TOML-Format (`[[price]]`), überlagert `built_in_models()` | **Implementiert (M1)** |
| `data/batch_jobs.json` | Toleranter Import in SQLite-Tabellen `jobs`, `job_rows`, `row_files` (inkl. älterer Einträge ohne `provider`, `pdfs`, `mode`, optionaler `tool`/`files`, String- oder Objekt-Fehler) | **Implementiert (M1)** |
| `data/artifacts/...` | Lokale Ablage unter `<data_dir>/artifacts/`, Inline-Bildvorschau, PDF-Schnellansicht (`pdfjs-dist` offline) & Öffnen via `xdg-open` | **Implementiert (M3)** |
| `conf/credentials.json` | Google-Drive-OAuth2-Flow (`drive.readonly`, Loopback + PKCE); optional eingebetteter Build-Time-App-Client + In-App-Einrichtungsassistent (Override als `credentials.json`, `0600`); Token im GNOME Keyring statt `token.json` | **Implementiert (M5, #9, #106)** |

### Kostenrechnung (`models.rs`, `pricefile.rs`, `pricing.rs`)

- Exakte Dezimalarithmetik mit `rust_decimal::Decimal` (vermeidet Rundungsfehler von `f64`).
- `built_in_models()` enthält denselben Stand wie `ai-batch-ui` (`PRICES_AS_OF = 2026-12-18`, `EFFORTS_AS_OF = 2026-12-18`), inklusive historischer Preisstände, Prompt-Längen-Stufen und `retired`-Modelle für alte Läufe.
- `Batch` rechnet mit `0.5 × Standardpreis`, `Hintergrund` und `LiveChat` mit `1.0 × Standardpreis`.
- Bei Gemini weist die Schätzung zusätzlich die Vergleichskosten der jeweils anderen Betriebsart aus.
- Bei Claude wird das Schreiben in den Prompt-Cache (`5m`: 1,25×, `1h`: 2×) analog `ai-batch-ui` eingerechnet, sofern entsprechende `usage`-Felder vorliegen.

---

## 6. Rust-Kompass für Java-/Scala-Entwickler

Wer von Java oder Scala kommt, findet fast alle Kernkonzepte in `aibui-core` direkt wieder:

| Java / Scala | Rust in diesem Projekt | Beispiel |
|---|---|---|
| Multi-Modul-`sbt` / Maven | Cargo-Workspace | `Cargo.toml` → `crates/aibui-core`, `apps/desktop/src-tauri` |
| `sealed trait` / ADT | `enum` mit Daten | `ExecutionMode`, `CoreError`, `KeySource`, `JobStatus` |
| `interface` / Typeclass | `trait` | `BatchProvider`, `LiveChatProvider`, `SecretStore` |
| `Either<E, A>` / `Option<A>` | `Result<T, CoreError>` / `Option<T>` | Überall statt Exceptions/`null` |
| `BigDecimal` | `rust_decimal::Decimal` | Alle Preise & Kostenschätzungen |
| `case class` / Java `record` | `struct` + `#[derive(Debug, Clone, Serialize, Deserialize)]` | `JobEntry`, `JobRow`, `PriceTier` |
| JUnit / ScalaTest + Mocks | `#[cfg(test)]` + Trait-Fakes | `InMemorySecretStore`, `JobStore::open_in_memory()` |
| `try-with-resources` | RAII (`Drop`) | SQLite-Verbindung & `MutexGuard` werden automatisch freigegeben |

**Tipps für den Einstieg:**
- In Fachlogik-Modulen lieber mit owned Strings (`String`) und `Clone` arbeiten statt unnötig komplexe Lifetimes (`'a`) einzuführen.
- `cargo clippy` und die Compiler-Fehlermeldungen wie einen sehr genauen Pair-Programmer lesen.

---

## 7. Roadmap (Meilensteine)

| Meilenstein | Umfang | Status |
|---|---|---|
| **M1: Architektur & Grundgerüst** | ADR-001, Cargo-Workspace, `aibui-core` (Modelle, Preise, `prices.toml`, Validierung, SQLite, Legacy-Import, Keyring, Provider-Traits), Tauri-v2- + Svelte-5-Shell, CI | **Dieser PR** |
| **M2: Echte Batch-Provider & Tokio-Polling** | HTTP-Schicht & Datei-Hash-Cache (#2), Gemini-Provider (#3), `JobRunner`, Tokio-Polling, `job-event`, XDG-Dateidialog & Verlaufsaktionen (#6), Gemini-Live-Verifikation (#13), Auto-Naming-UI, Titel-/Beschreibungsbearbeitung & erweiterte Suche (#14) sowie Zeilenfehler, `finish_notice`, Kostenvergleich & Metadaten in `JobDetail` (#23) umgesetzt; OpenAI (#4) und Claude (#5) offen | In Arbeit |
| **M3: Rich-UI & Artefakte** | Mermaid-Diagramme (offline, Fallback bei Syntaxfehler), KaTeX-Mathematik (währungssicher), Klartext-Kopie, vollständiger Markdown-Export mit sicherem `JobEntryDto::file_stem` (#21), Inline-Bildvorschau (PNG/JPG/WEBP/GIF/SVG), Lazy-PDF-Schnellansicht (`pdfjs-dist`, lokaler Worker), Office-Karten mit `xdg-open` & „Speichern unter…“, enge CSP ohne `'unsafe-eval'` (#7) sowie Detail-Inspektionsansichten in `JobDetail` (gesendete Anfrage inkl. nummerierter Dateireihenfolge, Systemanweisung & sortierter Prompts, kopierbarer Verlaufstext, aufklappbare Roh-Usage-Ansicht `usage.raw`, #26) | **Umgesetzt** |
| **M4: Live-/Streaming-Chat** | Implementierung von `LiveChatProvider` mit SSE-Streaming (Gemini, OpenAI, Claude inkl. Files-API-Upload & SHA-256-Cache), ein-/ausklappbarem Denkprozess, zuverlässigem Stream-Abbruch, SQLite-Persistenz (Schema v6, `job_rows.thinking`, `job_rows.replay_steps_json`, `jobs.container_id`), 4. Tab „Live-Chat“, „Aus Batch-Antwort Live-Chat starten“ und Offline-Tests (#8), opt-in Live-Verifikation inkl. Claude-5-`display: "summarized"`-Fix (#70), Live-Chat-Komfort & Parität (#71: nicht-blockierendes Auto-Naming, Retry in-place, Verlauf kopieren, direkter Markdown-Export, Multi-Turn-Thinking-Hinweis, Eingabeschutz bei „Neuer Chat“), Code-Ausführung & Claude-Prompt-Cache (1h) (#72: Gemini-Inline-Bilder & Claude-Sandbox-Dateien als `ArtifactCard`, anbieterabhängige Toggles via `FeatureToggles.svelte`, Persistenz in `jobs.cache_enabled` / `jobs.code_enabled`), opt-in Live-Verifikation (#76), gezieltes Nachladen fehlgeschlagener Claude-Artefakte direkt an der `ArtifactCard` (#77), Migration der Claude Files API auf GA inkl. `expires_in_seconds` / Remote-Ablaufprüfung (#79), `$OUTPUT_DIR`-UI-Hinweis/Tooltip & Upgrade auf `code_execution_20260521` (#80), Claude-Container-Wiederverwendung (`jobs.container_id`), dualer Reset bei abgelaufenen/nicht verfügbaren Containern & automatische `pause_turn`-Fortsetzung (#84), Evaluation & ADR-002 zur Nutzung eines privaten Google-AI-Pro-Accounts inkl. UI-Hinweis in `SettingsPanel.svelte` (#67), `container_upload`-Blöcke für Analysedateien & moderne Office-Formate (`.csv`, `.tsv`, `.xlsx`, `.xls`, `.json`, `.xml`, `.docx`, `.pptx`) inkl. UI-Kostenhinweis (#85) sowie Opt-in-Live-Verifikation für `container_upload` (`.csv`, `.xlsx`, `.docx`, `.pptx`, `cache_control` 1h & Multi-Turn-Container-Reuse, #91) | **Umgesetzt** |
| **M5: Google Drive & Releases** | OAuth-Drive-Picker für PDFs/Docs inkl. PKCE & Schlüsselbund (#9), Opt-in Live- & Ubuntu-26.04-Abnahme (#104), Build-Time-OAuth-Client & In-App-Einrichtungsassistent (#106), reproduzierbare `.deb`-Artefakte per GitHub Releases inkl. `SHA256SUMS.txt` und Node-24-CI-Actions (#10) | **In Arbeit** (`.deb`-Release-Pipeline #10 sowie Google Drive #9, #104 & #106 umgesetzt; Gemini-4-Caching-Steuerung #98 und Migration des Gemini-Live-Chats auf die Interactions API #132 umgesetzt; Speicherverwaltung #105 sowie Gemini-Caching #133/#134 offen) |
