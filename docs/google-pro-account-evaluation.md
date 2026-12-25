# Evaluation & ADR-002: Nutzung eines privaten Google-AI-Pro-Accounts zusätzlich/alternativ zum Gemini-API-Key

> **Bezug:** [longliveenduro/ai-batch-rusty-ui#67](https://github.com/longliveenduro/ai-batch-rusty-ui/issues/67) („M4: Evaluation: Nutzen eines Google Pro Accounts möglich?“)
> **Stand:** 25.12.2026
> **Status:** Entschieden (`ADR-002`)
> **Fokus:** Ausschließlich privates **Google-AI-Pro-Abo** (`@gmail.com`).

---

## 1. Kurzfazit (TL;DR)

- **Direkte Nutzung als API-Key-Ersatz („Mit Google anmelden“ auf das Consumer-Abo-Kontingent): Nein.**
  Google trennt strikt zwischen Consumer-Abos (*Google AI Pro*) und Developer-APIs (*Google AI Studio* / *Generative Language API*). Das Extrahieren, Proxying oder Wiederverwenden von Consumer-OAuth-Tokens (etwa aus Gemini CLI / Gemini Code Assist / `cloudcode-pa.googleapis.com`) oder Web-Cookies in Drittanbieter-Apps verstößt ausdrücklich gegen die Nutzungsbedingungen und birgt ein reales Sperrrisiko (`TOS_VIOLATION`, HTTP 403). Außerdem decken Consumer-/CLI-Pfade die Kernfunktionen dieser App (Batch API mit 50 % Rabatt, Interactions API / Long Decode, Files API mit SHA-256-Cache, `usage.raw`) nicht ab.
- **Indirekte Nutzung über die enthaltenen monatlichen Developer-Credits (\$10 USD/Monat) + bestehenden Gemini-API-Key: Ja – sofort, ToS-konform und ohne Code-Änderungen am HTTP-Layer nutzbar.**
  Ein privates Google-AI-Pro-Abo (`@gmail.com`) beinhaltet über das *Google Developer Program* monatlich **\$10 USD Google-Cloud-/GenAI-Credits** (kumulierend, je Gutschrift 12 Monate gültig), die direkt in Google AI Studio eingelöst und über den bestehenden `GEMINI_API_KEY` (gespeichert im Ubuntu-Schlüsselbund) verbraucht werden können.
- **Offizielles Gemini-API-OAuth2 (`generativelanguage.googleapis.com`): Technisch/rechtlich möglich, aber kein Zugriff auf die Pro-Abo-Flatrate.**
  Es rechnet über exakt dasselbe Google-Cloud-Billing-Konto ab wie ein API-Key – bei erheblich höherem Einrichtungs- und Wartungsaufwand für Endnutzer. Daher bewusst nicht verfolgt; OAuth2 bleibt in `ai-batch-rusty-ui` für M5 ([#9](https://github.com/longliveenduro/ai-batch-rusty-ui/issues/9), Google Drive) reserviert.

---

## 2. Bewertungsmatrix

| Ansatz | ToS-konform? | Nutzt Google-AI-Pro-Abo? | Batch / Long Decode / Files API | Datenschutz (EWR / DE) | Setup- & Wartungsaufwand | Bewertung |
|---|---|---|---|---|---|---|
| **1. Indirekt: \$10/Monat Developer-Credits + Gemini-API-Key** | **Ja** | **Ja** (indirekt über monatliches Guthaben) | **Vollständig** (100 % Parität inkl. 50 % Batch-Rabatt & `usage.raw`) | **Paid-Services-Standard** (kein Modelltraining auf Prompts) | **Minimal** (einmaliges Einlösen in AI Studio, App unverändert) | **Empfohlen** (sofort nutzbar) |
| **2. Direkt: Consumer-OAuth / CLI-Token (`cloudcode-pa.googleapis.com`) oder Web-Cookies** | **Nein** (`TOS_VIOLATION`-Risiko) | Ja (unzulässige Zweckentfremdung) | **Nein** (keine Batch API, kein Long Decode, keine Files API) | Consumer-Bedingungen, nicht für Drittanbieter-API-Clients | Hoch & fragil (undokumentierte Endpunkte, Kontosperre droht) | **Abgelehnt** |
| **3. Offizielles Gemini-API-OAuth2 (`Authorization: Bearer` + `x-goog-user-project`)** | **Ja** | **Nein** (dasselbe Cloud-Billing wie API-Key) | Ja (mit erhöhtem Auth-/Header-Aufwand) | Abhängig vom verknüpften Billing-Projekt | Hoch (GCP-Projekt, Consent-Screen, 7-Tage-Token-Ablauf im Testing-Status, Verifizierung) | **Abgelehnt** (kein Mehrwert ggü. API-Key) |
| **4. Lokales Wrapping offizieller CLI-Runtimes (Headless / ACP)** | **Eingeschränkt / Risiko** (Drittanbieter-UI-Wrapper auf Consumer-OAuth unzulässig) | Consumer-OAuth im Wrapper problematisch | **Nein** (keine Batch API, kein Long Decode, kein SHA-256-Files-Cache) | Consumer-Bedingungen | Hoch (externe Runtime widerspricht ADR-001) | **Abgelehnt** |

---

## 3. Detailanalyse

### 3.1 Empfohlener Weg: Private Google-AI-Pro-Credits (\$10/Monat) über Google AI Studio

Ein privates **Google-AI-Pro-Abo** (ca. 19,99 USD bzw. 21,99 EUR/Monat) enthält über die integrierten *Google Developer Program*-Vorteile monatlich **\$10 USD in Google-Cloud-/GenAI-Credits**, die sich auf die Nutzung der Gemini Developer API anrechnen lassen:

- **Guthabenmechanik:** Die monatlichen Gutschriften kumulieren sich über Monate hinweg; jede einzelne Gutschrift bleibt bis zu **12 Monate** gültig.
- **Berechtigung (Eligibility):** Gilt ausschließlich für ein **persönliches `@gmail.com`-Konto** als primärer Abo-Inhaber (Mindestalter 18+). Nicht abgedeckt sind fremdverwaltete Konten, reine Familienmitglieder ohne Hauptabo oder Drittanbieter-Bundles.
- **Zwei-Töpfe- / Prepay-Hinweis (wichtig in der Praxis):** Google AI Studio nutzt für Paid Tiers das **Prepay-Billing-Modell**. Die monatlichen Cloud-Credits schalten den Paid Tier **nicht** von selbst frei und erscheinen nicht automatisch als AI-Studio-Prepay-Startguthaben. Erforderlich ist ein verknüpftes Prepay-Billing-Konto mit einer kleinen Ersteinzahlung (typisch \$5 USD, je nach Region/Zahlungsprofil abweichend) und aktivem positiven Barbestand (> \$0). Danach werden die monatlichen **\$10-Credits automatisch vor dem eigenen Prepay-Guthaben verrechnet**.
- **EWR-/DE-Konformität & Datenschutz:** Laut den *Gemini API Additional Terms of Service* dürfen API-Clients für Nutzer im Europäischen Wirtschaftsraum (EWR), in der Schweiz und im Vereinigten Königreich ausschließlich über **Paid Services** betrieben werden (kein Free Tier). Durch das verknüpfte Billing-Konto ist diese Vorgabe erfüllt; im Paid-Tarif garantiert Google, dass Prompts und Antworten nicht zum Modelltraining verwendet werden.

#### Einrichtung in 4 Schritten für `ai-batch-rusty-ui`

1. Auf `aistudio.google.com` mit demselben persönlichen `@gmail.com`-Konto anmelden, das das Google-AI-Pro-Abo trägt.
2. Ein Prepay-Billing-Konto verknüpfen und die kleine Mindestersteinzahlung (typisch \$5 USD) leisten.
3. Im Credit-Dialog die Option **Claim monthly credits** ausführen (ein fehlendes Google-Developer-Program-Profil wird dabei automatisch angelegt) und die automatische Anrechnung zukünftiger Monatsgutschriften aktivieren.
4. Einen Gemini-API-Key erstellen (Best Practice: Key in der Google Cloud Console auf die *Generative Language API* einschränken) und in `ai-batch-rusty-ui` unter **Einstellungen → API-Keys → Gemini** im Ubuntu-Schlüsselbund speichern.

#### Volle Feature-Parität in `ai-batch-rusty-ui`

- **Batch API (50 % Rabatt):** \$10/Monat entspricht im Batch-Modus effektiv rund **\$20 Standard-Token-Gegenwert**.
- **Hintergrund / Long Decode (Interactions API):** Uneingeschränkt verfügbar.
- **Files API + SHA-256-Cache & Code-Ausführung:** Vollständig über `x-goog-api-key` unterstützt.
- **Live-Chat (SSE) & `usage.raw`:** Unverändert verfügbar.
- **Rate-Limits beachten:** Die Gemini API erzwingt unabhängig vom Guthaben getrennte Grenzwerte für RPM, TPM und RPD (bei Überschreitung HTTP `429 Too Many Requests`).

### 3.2 Warum Consumer-OAuth, CLI-Token-Reuse und Web-Cookies ausgeschlossen sind

- **Verstoß gegen die Nutzungsbedingungen:** Google untersagt in der offiziellen Gemini-CLI-/Code-Assist-Dokumentation ausdrücklich, die zugrundeliegenden Dienste (wie Gemini Code Assist oder interne Endpunkte à la `cloudcode-pa.googleapis.com`) über Drittanbieter-Software oder weiterverwendete CLI-OAuth-Tokens anzusprechen. Solche Zugriffe können zu automatisierten `TOS_VIOLATION`-Sperren (HTTP `403`) bzw. zur Einschränkung oder Sperrung des Kontos führen.
- **Web-Cookies / Browser-Scraping:** Ebenso unzulässig, instabil gegenüber UI-/Token-Änderungen und aus Sicherheitsgründen (volle Sitzungsprivilegien im Desktop-Schlüsselbund) nicht vertretbar.
- **Fehlende Kernfunktionen:** Weder die Consumer-Chat-Oberfläche noch Code-Assist-Endpunkte bieten die Gemini Batch API, die Interactions API (Long Decode), die Files API mit 48-h-TTL oder ein stabiles Cache-Prefix mit exakter Roh-Usage (`usage.raw`).

### 3.3 Warum offizielles Gemini-API-OAuth2 keinen Vorteil als API-Key-Alternative bringt

- **Kein Zugriff auf die Pro-Flatrate:** Offizielles OAuth2 gegen `generativelanguage.googleapis.com` (`Authorization: Bearer <access_token>` plus `x-goog-user-project: <gcp-project-id>`, Scopes wie `https://www.googleapis.com/auth/generative-language` oder `https://www.googleapis.com/auth/cloud-platform`) rechnet immer gegen das zugeordnete Google-Cloud-Billing-Projekt ab – exakt wie ein API-Key.
- **Unverhältnismäßiger Endnutzer-Aufwand:** Jeder Nutzer müsste ein eigenes Google-Cloud-Projekt anlegen, die *Generative Language API* aktivieren, einen OAuth-Consent-Screen konfigurieren (im Status *Testing* laufen Refresh-Tokens nach 7 Tagen ab; eine öffentliche Freigabe erfordert eine Google-App-Verifizierung für sensitive Scopes), eine Desktop-Client-ID (`client_secret.json`) erstellen und einen lokalen Loopback-/PKCE-Flow inkl. Token-Erneuerung durchlaufen.
- **Klare Trennung zu M5:** OAuth2 wird in `ai-batch-rusty-ui` bewusst erst für die Google-Drive-Integration ([#9](https://github.com/longliveenduro/ai-batch-rusty-ui/issues/9)) mit eng begrenztem `drive.readonly`-Scope benötigt.

### 3.4 Warum lokales CLI-Wrapping (Headless / ACP) nicht passt

- **ToS-Risiko:** Auch wenn das lokale Ausführen der offiziellen, unveränderten CLI-Runtime für eigene Skripte vorgesehen ist, bleibt das Einbetten oder Proxying von Consumer-OAuth-Anmeldungen in eine Drittanbieter-Desktop-UI ein Richtlinienrisiko.
- **Architekturbruch zu ADR-001:** Eine zusätzliche externe Node-/CLI-Laufzeitabhängigkeit widerspricht dem Ziel aus [`architecture.md`](architecture.md) (ein einzelnes `.deb`-Paket ohne externe Runtime).
- **Funktionsverlust:** Keine Abdeckung für Gemini Batch API, Long Decode, Files API + SHA-256-Cache, präzise Kostenschätzung oder `usage.raw`.

---

## 4. Architekturentscheidung (ADR-002)

- **Status:** Entschieden (25.12.2026)
- **Kontext:** Issue [#67](https://github.com/longliveenduro/ai-batch-rusty-ui/issues/67) prüfte, ob ein privates Google-AI-Pro-Abo zusätzlich oder alternativ zum Gemini-API-Key genutzt werden kann.
- **Entscheidung:**
  1. `ai-batch-rusty-ui` bleibt für Google Gemini bei der bestehenden **API-Key-Authentifizierung** (`x-goog-api-key`, gespeichert im GNOME Keyring via `SecretStore` bzw. `GEMINI_API_KEY`).
  2. Es werden **kein Consumer-OAuth**, **kein CLI-/Cookie-Wrapper** und **kein separates Gemini-GCP-OAuth2** implementiert.
  3. Die indirekte Nutzung eines privaten Google-AI-Pro-Abos über die monatlichen **\$10-USD-Developer-Credits** in Google AI Studio wird in dieser Dokumentation beschrieben und als kompakter Hinweis bei ausgewähltem Anbieter *Gemini* in `SettingsPanel.svelte` sichtbar gemacht.
  4. Es entstehen **keine** neuen Folgetickets für Gemini-OAuth2 oder alternative Anmeldewege.
- **Konsequenzen:**
  - Kein Code- oder Abhängigkeitszuwachs im Rust-Core (`aibui-core`), keine neue Secret-Art im Schlüsselbund, kein `TOS_VIOLATION`-Risiko.
  - Sofortige, vollständige Nutzung aller Gemini-Funktionen (Batch, Hintergrund/Long Decode, Files API, Live-Chat) unter den EWR-Paid-Service-Bedingungen.
  - **Neubewertung erst dann**, wenn Google eine offizielle, ToS-konforme OAuth-Schnittstelle mit direkter Anrechnung privater Google-AI-Pro-Kontingente für Drittanbieter-Apps und Unterstützung von Batch-/Interactions-APIs bereitstellt.

---

## 5. Verifizierte Quellen (geprüft am 25.12.2026, alle HTTP 200)

- Gemini API – API-Keys: https://aistudio.google.com/docs/api-key
- Gemini API – Billing & Prepay: https://aistudio.google.com/docs/billing
- Gemini API – OAuth-Authentifizierung: https://aistudio.google.com/docs/oauth
- Gemini API – Additional Terms of Service (inkl. EWR/CH/UK): https://aistudio.google.com/docs/terms
- Google AI Studio: https://aistudio.google.com/
- Google AI Plans (Google One): https://one.google.com/about/google-ai-plans/
- Google Developer Program – Pläne & monatliche Credits: https://developers.google.com/program/plans-and-pricing
- Gemini CLI – Terms of Service & Privacy (Drittanbieter-/OAuth-Verbot): https://geminicli.com/docs/resources/tos-privacy/
- Gemini CLI – Authentifizierung: https://geminicli.com/docs/get-started/authentication/
