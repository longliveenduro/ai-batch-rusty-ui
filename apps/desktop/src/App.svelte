<script lang="ts">
  import { onMount } from 'svelte';
  import MarkdownView from './lib/MarkdownView.svelte';
  import {
    deleteApiKey,
    getApiKeyStatuses,
    getAppInfo,
    getModelPricing,
    importLegacyJobs,
    listJobs,
    listModels,
    listProviders,
    setApiKey,
    validateFiles,
    type AppInfo,
    type ExecutionMode,
    type JobEntry,
    type KeyStatus,
    type ModelItem,
    type ModelPricingOverview,
    type ProviderId,
    type ProviderSpec,
  } from './lib/api';

  type TabId = 'new' | 'jobs' | 'settings';

  const DEMO_MARKDOWN = `### Beispiel-Antwort (M1-Vorschau)

So werden LLM-Antworten in **AI Batch Rusty UI** dargestellt – mit GFM-Tabellen, Syntax-Highlighting und **Kopieren**-Button an jeder Code-Box:

| Baustein | Status | Hinweis |
|---|---|---|
| \`aibui-core\` | **Bereit (M1)** | Modelle, Preise, \`prices.toml\`, SQLite, Legacy-Import |
| Batch-APIs (\`reqwest\`) | Geplant (M2) | Gemini Batch & Hintergrund, OpenAI, Claude |
| Mermaid, KaTeX & Office-Artefakte | Geplant (M3) | PDF-Vorschau + Öffnen per \`xdg-open\` |
| Live-/Streaming-Chat | Geplant (M4) | Über das vorbereitete \`LiveChatProvider\`-Trait |
| Google Drive | Geplant (M5) | OAuth-Picker für PDFs und Docs |

\`\`\`rust
// Stabiler Prefix für maximale Cache-Trefferquote:
// [Systemanweisung] -> [Dateien in fester Reihenfolge] -> [Prompt]
pub fn estimate_batch_factor() -> &'static str {
    "50 % des Standardpreises (Gemini Hintergrund: 100 %)"
}
\`\`\``;

  const DEMO_JOB: JobEntry = {
    name: 'demo/m1-preview',
    provider: 'gemini',
    mode: 'batch',
    label: 'M1-Vorschau: Rich-Markdown & Artefakt-Karten',
    model: 'gemini-4-carbon',
    files: ['architektur.pdf'],
    created: '2026-12-19T19:30:00',
    status: 'succeeded',
    estimated_total_usd: '0.0124',
    rows: [
      {
        key: 'prompt-1',
        prompt: 'Zeige die geplante Architektur und einen Beispiel-Codeblock.',
        text: DEMO_MARKDOWN,
        model: 'gemini-4-carbon',
        finish: 'STOP',
        usage: { input: 1450, cached: 800, thinking: 120, output: 340, tool: 0 },
        files: [
          { id: 'demo-img', name: 'diagramm.png (Demo)', path: null, size: 42_120, error: null },
          { id: 'demo-xlsx', name: 'auswertung.xlsx (Demo)', path: null, size: 18_432, error: null },
        ],
      },
    ],
  };

  let activeTab = $state<TabId>('new');
  let appInfo = $state<AppInfo | null>(null);
  let providers = $state<ProviderSpec[]>([]);
  let selectedProvider = $state<ProviderId>('gemini');
  let selectedMode = $state<ExecutionMode>('batch');
  let models = $state<ModelItem[]>([]);
  let selectedModel = $state('');
  let pricing = $state<ModelPricingOverview | null>(null);
  let keyStatuses = $state<KeyStatus[]>([]);

  // Formular „Neue Anfrage“
  let filesInput = $state('bericht.pdf\nnotizen.md');
  let fileProblems = $state<string[]>([]);
  let systemPrompt = $state('Antworte präzise auf Deutsch mit klaren Überschriften.');
  let promptsText = $state('Fasse die Kernaussagen zusammen.\n---\nListe offene Risiken als Tabelle auf.');
  let selectedEffort = $state('Standard');
  let maxOutputTokens = $state(32768);
  let enablePromptCache = $state(false);
  let enableCodeExecution = $state(false);
  let submitHint = $state('');

  // Tab „Jobs & Ergebnisse“
  let searchQuery = $state('');
  let storedJobs = $state<JobEntry[]>([]);
  let selectedJobName = $state<string>(DEMO_JOB.name);

  // Tab „Import & Einstellungen“
  let apiKeyInput = $state('');
  let apiKeyProvider = $state<ProviderId>('gemini');
  let legacyPath = $state('');
  let settingsMessage = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);

  const currentProvider = $derived(
    providers.find((p) => p.provider === selectedProvider) ?? null,
  );
  const currentModel = $derived(models.find((m) => m.name === selectedModel) ?? null);
  const currentKeyStatus = $derived(
    keyStatuses.find((k) => k.provider === selectedProvider) ?? null,
  );
  const parsedFileNames = $derived(
    filesInput
      .split('\n')
      .map((line) => line.trim())
      .filter(Boolean),
  );
  const promptCount = $derived(
    promptsText
      .split(/^\s*---\s*$/m)
      .map((p) => p.trim())
      .filter(Boolean).length,
  );
  const visibleJobs = $derived(storedJobs.length > 0 ? storedJobs : [DEMO_JOB]);
  const selectedJob = $derived(
    visibleJobs.find((j) => j.name === selectedJobName) ?? visibleJobs[0] ?? null,
  );

  async function refreshProviderData(provider: ProviderId) {
    const loadedModels = await listModels(provider);
    models = loadedModels;
    const best = loadedModels.find((m) => m.best) ?? loadedModels[0];
    selectedModel = best?.name ?? '';
    selectedEffort = 'Standard';

    const spec = providers.find((p) => p.provider === provider);
    if (spec && !spec.supported_modes.includes(selectedMode)) {
      selectedMode = 'batch';
    }
    if (selectedMode === 'background' && spec?.max_output_tokens_background) {
      maxOutputTokens = 262144;
    } else if (spec) {
      maxOutputTokens = Math.min(32768, spec.max_output_tokens_batch);
    }

    if (selectedModel) {
      pricing = await getModelPricing(provider, selectedModel);
    } else {
      pricing = null;
    }
    fileProblems = await validateFiles(provider, parsedFileNames);
  }

  async function refreshJobs() {
    const rows = await listJobs(searchQuery);
    storedJobs = rows;
    if (rows.length > 0 && !rows.some((j) => j.name === selectedJobName)) {
      selectedJobName = rows[0].name;
    } else if (rows.length === 0) {
      selectedJobName = DEMO_JOB.name;
    }
  }

  onMount(async () => {
    const [info, specs, keys] = await Promise.all([
      getAppInfo(),
      listProviders(),
      getApiKeyStatuses(),
    ]);
    appInfo = info;
    providers = specs;
    keyStatuses = keys;
    await refreshProviderData(selectedProvider);
    await refreshJobs();
  });

  async function onProviderChange(provider: ProviderId) {
    selectedProvider = provider;
    submitHint = '';
    await refreshProviderData(provider);
  }

  async function onModelChange() {
    selectedEffort = 'Standard';
    if (selectedModel) {
      pricing = await getModelPricing(selectedProvider, selectedModel);
    }
  }

  function onModeChange(mode: ExecutionMode) {
    selectedMode = mode;
    if (mode === 'background' && currentProvider?.max_output_tokens_background) {
      maxOutputTokens = 262144;
    } else if (currentProvider) {
      maxOutputTokens = Math.min(32768, currentProvider.max_output_tokens_batch);
    }
  }

  async function onValidateFiles() {
    fileProblems = await validateFiles(selectedProvider, parsedFileNames);
  }

  function onStartPlaceholder() {
    submitHint =
      'Die echten HTTP-Aufrufe gegen Gemini, OpenAI und Claude sowie das laufende Tokio-Polling folgen in Meilenstein M2. Konfiguration, Dateiprüfung und Kostenmodell sind bereits aktiv.';
  }

  async function onSaveKey() {
    settingsMessage = null;
    try {
      await setApiKey(apiKeyProvider, apiKeyInput);
      apiKeyInput = '';
      keyStatuses = await getApiKeyStatuses();
      settingsMessage = { kind: 'ok', text: 'API-Key sicher im Schlüsselbund gespeichert.' };
    } catch (err) {
      settingsMessage = { kind: 'err', text: String(err) };
    }
  }

  async function onDeleteKey(provider: ProviderId) {
    settingsMessage = null;
    try {
      await deleteApiKey(provider);
      keyStatuses = await getApiKeyStatuses();
      settingsMessage = { kind: 'ok', text: 'API-Key aus dem Schlüsselbund entfernt.' };
    } catch (err) {
      settingsMessage = { kind: 'err', text: String(err) };
    }
  }

  async function onImportLegacy() {
    settingsMessage = null;
    try {
      const report = await importLegacyJobs(legacyPath.trim());
      await refreshJobs();
      settingsMessage = {
        kind: 'ok',
        text: `Import abgeschlossen: ${report.imported} neu, ${report.updated} aktualisiert (${report.total} gesamt).`,
      };
    } catch (err) {
      settingsMessage = { kind: 'err', text: String(err) };
    }
  }

  function formatSize(bytes: number | null): string {
    if (bytes === null) return '';
    if (bytes < 1024) return `${bytes} B`;
    return `${(bytes / 1024).toFixed(1)} KB`;
  }
</script>

<div class="app-shell">
  <aside class="sidebar">
    <div class="brand">
      <div class="brand-badge">AB</div>
      <div>
        <h1>AI Batch Rusty UI</h1>
        <span>Ubuntu 26.04 · Wayland · M1</span>
      </div>
    </div>

    <div class="field">
      <label for="provider-select">Anbieter</label>
      <div class="segmented" id="provider-select">
        {#each providers as spec (spec.provider)}
          <button
            type="button"
            class={{ active: selectedProvider === spec.provider }}
            onclick={() => onProviderChange(spec.provider)}
          >
            {spec.display_name}
          </button>
        {/each}
      </div>
    </div>

    <div class="field">
      <label for="mode-select">Betriebsart</label>
      <select
        id="mode-select"
        value={selectedMode}
        onchange={(e) => onModeChange((e.currentTarget as HTMLSelectElement).value as ExecutionMode)}
      >
        <option value="batch">Batch (50 % Rabatt)</option>
        {#if currentProvider?.has_background}
          <option value="background">Hintergrund (Long Decode, Standardpreis)</option>
        {/if}
        <option value="live_chat" disabled>Live-Chat / Streaming (geplant – M4)</option>
      </select>
    </div>

    <div class="field">
      <label for="model-select">Modell</label>
      <select id="model-select" bind:value={selectedModel} onchange={onModelChange}>
        {#each models as item (item.name)}
          <option value={item.name}>
            {item.name}{item.best ? ' ★' : ''}{item.custom ? ' (prices.toml)' : ''}
          </option>
        {/each}
      </select>
    </div>

    <div class="card">
      <h3>Kosten (USD / 1 Mio. Token)</h3>
      {#if pricing}
        <table class="price-table">
          <thead>
            <tr>
              <th>Tarif</th>
              <th>In</th>
              <th>Out</th>
              <th>Cache</th>
            </tr>
          </thead>
          <tbody>
            {#each pricing.rows as row (row.label)}
              <tr>
                <td>{row.label}</td>
                <td>{row.input}</td>
                <td>{row.output}</td>
                <td>{row.cache}</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if appInfo}
          <p class="muted" style="margin: 8px 0 0;">
            Stand: {appInfo.prices_as_of} · inkl. Denk-Token
          </p>
        {/if}
      {:else}
        <p class="muted">Kein Preis hinterlegt.</p>
      {/if}
    </div>

    <div class="card">
      <h3>API-Key-Status</h3>
      {#if currentKeyStatus?.configured}
        <span class="badge ok">
          Konfiguriert ({currentKeyStatus.source === 'keyring' ? 'Schlüsselbund' : currentKeyStatus.source})
        </span>
      {:else}
        <span class="badge warn">Nicht gesetzt ({currentProvider?.env_var_name})</span>
      {/if}
      <p class="muted" style="margin: 8px 0 0;">
        Verwaltung im Tab „Import & Einstellungen“.
      </p>
    </div>
  </aside>

  <main class="main">
    <header class="topbar">
      <nav class="tabs">
        <button
          type="button"
          class={['tab-btn', { active: activeTab === 'new' }]}
          onclick={() => (activeTab = 'new')}
        >
          Neue Anfrage
        </button>
        <button
          type="button"
          class={['tab-btn', { active: activeTab === 'jobs' }]}
          onclick={() => (activeTab = 'jobs')}
        >
          Jobs & Ergebnisse
        </button>
        <button
          type="button"
          class={['tab-btn', { active: activeTab === 'settings' }]}
          onclick={() => (activeTab = 'settings')}
        >
          Import & Einstellungen
        </button>
      </nav>
      <div class="row">
        <span class="badge accent">
          {appInfo?.runtime_mode === 'tauri' ? 'Tauri Desktop' : 'Browser-Vorschau'}
        </span>
      </div>
    </header>

    <section class="content">
      {#if appInfo && appInfo.price_problems.length > 0}
        <div class="notice warn">
          <strong>Hinweise zu <code>prices.toml</code>:</strong>
          <ul>
            {#each appInfo.price_problems as prob}
              <li>{prob}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if activeTab === 'new'}
        <div class="card">
          <h2>Neue Anfrage ({currentProvider?.display_name ?? selectedProvider})</h2>
          <p class="muted" style="margin-top: 0;">
            Stabile Prefix-Reihenfolge: <code>[Systemanweisung] → [Dateien] → [Prompt]</code>.
            {currentProvider?.batch_window ?? ''}
          </p>

          <div class="field" style="margin-top: 12px;">
            <label for="files-input">
              Dateinamen prüfen (ein Name pro Zeile · {currentProvider?.files_hint ?? ''})
            </label>
            <textarea
              id="files-input"
              rows="3"
              bind:value={filesInput}
              oninput={onValidateFiles}
            ></textarea>
            <div class="row">
              <button type="button" class="btn" onclick={onValidateFiles}>
                Endungen für {currentProvider?.display_name} prüfen
              </button>
              <span class="muted">Google Drive Integration geplant für M5.</span>
            </div>
            {#if fileProblems.length > 0}
              <div class="notice err">
                {#each fileProblems as problem}
                  <div>{problem}</div>
                {/each}
              </div>
            {:else if parsedFileNames.length > 0}
              <div class="notice ok">
                Alle {parsedFileNames.length} Dateityp(en) werden von {currentProvider?.display_name} akzeptiert.
              </div>
            {/if}
          </div>

          <div class="field" style="margin-top: 14px;">
            <label for="system-input">Systemanweisung</label>
            <textarea id="system-input" rows="2" bind:value={systemPrompt}></textarea>
          </div>

          <div class="field" style="margin-top: 14px;">
            <label for="prompts-input">
              Prompts (mehrere mit <code>---</code> auf eigener Zeile trennen · {promptCount} erkannt)
            </label>
            <textarea id="prompts-input" rows="5" bind:value={promptsText}></textarea>
          </div>

          <div class="grid-2" style="margin-top: 14px;">
            <div class="field">
              <label for="effort-select">Denktiefe (Stand {appInfo?.efforts_as_of ?? '18.12.2026'})</label>
              <select id="effort-select" bind:value={selectedEffort}>
                <option value="Standard">Standard (Anbieter-Vorgabe)</option>
                {#each currentModel?.efforts ?? [] as level (level)}
                  <option value={level}>{level}</option>
                {/each}
              </select>
            </div>
            <div class="field">
              <label for="max-out-input">
                Max. Ausgabe-Token (Limit: {selectedMode === 'background'
                  ? currentProvider?.max_output_tokens_background
                  : currentProvider?.max_output_tokens_batch})
              </label>
              <input id="max-out-input" type="number" min="256" step="256" bind:value={maxOutputTokens} />
            </div>
          </div>

          {#if currentProvider?.supports_prompt_cache}
            <label class="checkbox-row" style="margin-top: 12px;">
              <input type="checkbox" bind:checked={enablePromptCache} />
              <span>Dateien im Prompt-Cache halten (1 Stunde, Schreiben 2× Eingabepreis)</span>
            </label>
          {/if}

          {#if currentProvider?.supports_code_execution && currentProvider.code_execution_label}
            <label class="checkbox-row" style="margin-top: 10px;">
              <input type="checkbox" bind:checked={enableCodeExecution} />
              <span>{currentProvider.code_execution_label}</span>
            </label>
          {/if}

          <div class="row" style="margin-top: 16px;">
            <button
              type="button"
              class="btn primary"
              disabled={fileProblems.length > 0 || promptCount === 0}
              onclick={onStartPlaceholder}
            >
              Batch starten (M2-Vorschau)
            </button>
          </div>

          {#if submitHint}
            <div class="notice warn" style="margin-top: 12px;">{submitHint}</div>
          {/if}
        </div>
      {:else if activeTab === 'jobs'}
        <div class="jobs-layout">
          <div class="card">
            <h3>Verlauf</h3>
            <div class="field" style="margin-bottom: 10px;">
              <input
                type="text"
                placeholder="Suchen (Name, Modell, Datei)…"
                bind:value={searchQuery}
                oninput={refreshJobs}
              />
            </div>
            <div style="display: flex; flex-direction: column; gap: 8px;">
              {#each visibleJobs as job (job.name)}
                <button
                  type="button"
                  class={['job-item', { selected: selectedJob?.name === job.name }]}
                  onclick={() => (selectedJobName = job.name)}
                >
                  <strong>{job.label || job.name}</strong>
                  <span class="muted">{job.model} · {job.status}</span>
                </button>
              {/each}
            </div>
            {#if storedJobs.length === 0}
              <p class="muted" style="margin-top: 10px;">
                Noch keine Einträge in SQLite – importiere eine bestehende
                <code>batch_jobs.json</code> im Tab „Import & Einstellungen“.
              </p>
            {/if}
          </div>

          <div class="card">
            {#if selectedJob}
              <div class="row" style="justify-content: space-between;">
                <div>
                  <h2 style="margin-bottom: 2px;">{selectedJob.label || selectedJob.name}</h2>
                  <span class="muted">
                    {selectedJob.provider} · {selectedJob.mode} · {selectedJob.model}
                    {#if selectedJob.estimated_total_usd}
                      · ca. {selectedJob.estimated_total_usd} USD
                    {/if}
                  </span>
                </div>
                <span class="badge ok">{selectedJob.status}</span>
              </div>

              {#each selectedJob.rows as row (row.key)}
                <div style="margin-top: 16px; padding-top: 12px; border-top: 1px solid var(--border);">
                  <p class="muted" style="margin: 0 0 8px;">
                    <strong>{row.key}</strong> · Prompt: {row.prompt}
                  </p>
                  {#if row.text}
                    <MarkdownView markdown={row.text} />
                  {:else}
                    <p class="muted">(Kein Textinhalt in dieser Zeile)</p>
                  {/if}
                  <p class="muted" style="margin: 10px 0 0;">
                    Token: In {row.usage.input} · Cache {row.usage.cached} · Denk {row.usage.thinking}
                    · Out {row.usage.output} · Tool {row.usage.tool}
                  </p>
                  {#if row.files.length > 0}
                    <div class="artifacts">
                      {#each row.files as file (file.id)}
                        <div class="artifact-card">
                          <span>📎</span>
                          <span>{file.name || file.id}</span>
                          {#if file.size !== null}
                            <span class="muted">({formatSize(file.size)})</span>
                          {/if}
                        </div>
                      {/each}
                    </div>
                  {/if}
                </div>
              {/each}
            {/if}
          </div>
        </div>
      {:else}
        <div class="card">
          <h2>API-Keys (Ubuntu Schlüsselbund / Secret Service)</h2>
          <p class="muted" style="margin-top: 0;">
            Schlüssel werden verschlüsselt im GNOME Keyring abgelegt – niemals in SQLite oder im Protokoll.
            Alternativ liest die App Umgebungsvariablen (<code>GEMINI_API_KEY</code>,
            <code>OPENAI_API_KEY</code>, <code>ANTHROPIC_API_KEY</code>).
          </p>

          <div class="grid-2" style="margin-top: 10px;">
            <div class="field">
              <label for="key-provider">Anbieter</label>
              <select id="key-provider" bind:value={apiKeyProvider}>
                {#each providers as spec (spec.provider)}
                  <option value={spec.provider}>{spec.display_name}</option>
                {/each}
              </select>
            </div>
            <div class="field">
              <label for="key-value">API-Key</label>
              <input id="key-value" type="password" placeholder="Key eingeben…" bind:value={apiKeyInput} />
            </div>
          </div>

          <div class="row" style="margin-top: 10px;">
            <button type="button" class="btn primary" onclick={onSaveKey}>Im Schlüsselbund speichern</button>
            <button type="button" class="btn danger" onclick={() => onDeleteKey(apiKeyProvider)}>
              Entfernen
            </button>
          </div>

          <table class="price-table" style="margin-top: 14px;">
            <thead>
              <tr>
                <th>Anbieter</th>
                <th>Env-Variable</th>
                <th>Status</th>
              </tr>
            </thead>
            <tbody>
              {#each keyStatuses as status (status.provider)}
                <tr>
                  <td>{status.display_name}</td>
                  <td style="text-align: right;"><code>{status.env_var_name}</code></td>
                  <td style="text-align: right;">
                    {#if status.configured}
                      <span class="badge ok">{status.source}</span>
                    {:else}
                      <span class="badge warn">fehlt</span>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>

        <div class="card">
          <h2>Migration aus <code>ai-batch-ui</code></h2>
          <p class="muted" style="margin-top: 0;">
            Importiere eine vorhandene <code>data/batch_jobs.json</code> in die lokale SQLite-Datenbank.
            <code>prices.toml</code> wird automatisch aus dem Konfigurationsordner gelesen.
          </p>
          <div class="field">
            <label for="legacy-path">Pfad zu <code>batch_jobs.json</code></label>
            <input
              id="legacy-path"
              type="text"
              placeholder="/pfad/zu/ai-batch-ui/data/batch_jobs.json"
              bind:value={legacyPath}
            />
          </div>
          <div class="row" style="margin-top: 10px;">
            <button type="button" class="btn primary" disabled={!legacyPath.trim()} onclick={onImportLegacy}>
              Nach SQLite importieren
            </button>
          </div>
        </div>

        {#if settingsMessage}
          <div
            class={[
              'notice',
              { ok: settingsMessage.kind === 'ok', err: settingsMessage.kind === 'err' },
            ]}
          >
            {settingsMessage.text}
          </div>
        {/if}

        {#if appInfo}
          <div class="card">
            <h3>Lokale Pfade</h3>
            <p class="muted" style="margin: 0;">
              Konfiguration: <code>{appInfo.config_dir}</code><br />
              Preisdatei: <code>{appInfo.prices_file}</code><br />
              SQLite-Datenbank: <code>{appInfo.db_file}</code>
            </p>
          </div>
        {/if}
      {/if}
    </section>
  </main>
</div>
