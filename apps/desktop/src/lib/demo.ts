import type { JobEntry } from './api';

export const DEMO_MARKDOWN = `### Beispiel-Antwort (Vorschau)

So werden LLM-Antworten in **AI Batch Rusty UI** dargestellt – mit GFM-Tabellen, Syntax-Highlighting und **Kopieren**-Button an jeder Code-Box:

| Baustein | Status | Hinweis |
|---|---|---|
| \`aibui-core\` | **Bereit (M2)** | Modelle, Preise, \`prices.toml\`, SQLite, HTTP, Datei-Cache, Gemini, JobRunner |
| OpenAI- & Claude-Provider | Geplant (#4 / #5) | Docken an \`DefaultProviderFactory\` an |
| Mermaid, KaTeX & Office-Artefakte | **Bereit (M3)** | PDF-Schnellansicht + Öffnen per \`xdg-open\` |
| Live-/Streaming-Chat | Verfügbar (M4) | Über \`LiveChatProvider\` mit SSE, Denkprozess & SQLite-Persistenz |
| Google Drive | **Bereit (M5)** | OAuth-Picker für PDFs und Docs |

#### Beispiel-Formel & Währungsbeträge (KaTeX)

Inline-Formel: $E = mc^2$ – normale Beträge wie $5 bis $10 oder $20.000 und $30.000 bleiben unberührt.

$$
\\text{Kosten}_{\\text{Batch}} = 0{,}5 \\cdot \\sum_i \\frac{t_i \\cdot p_i}{10^6}
$$

#### Beispiel-Diagramm (Mermaid)

\`\`\`mermaid
flowchart LR
    Prompt["Prompt + Dateien"] --> Batch["Batch / Long Decode"]
    Batch --> Render["Markdown, KaTeX & Mermaid"]
    Batch --> Art["Bilder, PDF & Office"]
\`\`\`

\`\`\`rust
// Stabiler Prefix für maximale Cache-Trefferquote:
// [Systemanweisung] -> [Dateien in fester Reihenfolge] -> [Prompt]
pub fn estimate_batch_factor() -> &'static str {
    "50 % des Standardpreises (Gemini Hintergrund: 100 %)"
}
\`\`\``;

export const DEMO_JOB: JobEntry = {
  name: 'demo/m1-preview',
  provider: 'gemini',
  mode: 'batch',
  label: 'Vorschau: Rich-Markdown & Artefakt-Karten',
  file_stem: 'Vorschau- Rich-Markdown & Artefakt-Karten',
  model: 'gemini-4-carbon',
  files: ['architektur.pdf'],
  file_paths: [],
  prompts: { 'prompt-1': 'Zeige die geplante Architektur und einen Beispiel-Codeblock.' },
  system: 'Antworte strukturiert auf Deutsch mit Tabellen, Formeln und Mermaid-Diagramm.',
  think: 'Standard',
  max_out: 32768,
  cache: null,
  code: false,
  description: null,
  created: '2026-12-19T19:30:00',
  status: 'succeeded',
  provider_state: 'JOB_STATE_SUCCEEDED',
  error: null,
  estimated_total_usd: '0.0124',
  rows_usd: { 'prompt-1': '0.0124' },
  comparison_label: 'Im Hintergrund-Modus',
  comparison_usd: '0.0248',
  rows: [
    {
      key: 'prompt-1',
      prompt: 'Zeige die geplante Architektur und einen Beispiel-Codeblock.',
      text: DEMO_MARKDOWN,
      model: 'gemini-4-carbon',
      finish: 'STOP',
      finish_notice: null,
      usage: {
        input: 1450,
        cached: 800,
        thinking: 120,
        output: 340,
        tool: 0,
        raw: {
          promptTokenCount: 1450,
          cachedContentTokenCount: 800,
          thoughtsTokenCount: 120,
          candidatesTokenCount: 340,
        },
      },
      error: null,
      secs: null,
      files: [
        { id: 'demo-img', name: 'diagramm.png (Demo)', path: null, size: 42_120, error: null },
        { id: 'demo-pdf', name: 'bericht.pdf (Demo)', path: null, size: 128_512, error: null },
        { id: 'demo-xlsx', name: 'auswertung.xlsx (Demo)', path: null, size: 18_432, error: null },
      ],
    },
  ],
};
