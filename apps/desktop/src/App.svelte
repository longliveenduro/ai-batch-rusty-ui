<script lang="ts">
  import { onMount } from 'svelte';
  import FilePicker from './lib/FilePicker.svelte';
  import JobDetail, { type PollErrorInfo } from './lib/JobDetail.svelte';
  import {
    cancelJob,
    continueJobConversation,
    deleteApiKey,
    deleteJob,
    generateJobLabel,
    getApiKeyStatuses,
    getAppInfo,
    getModelPricing,
    importLegacyJobs,
    listJobs,
    listModels,
    listProviders,
    onJobEvent,
    pollJobNow,
    reuseJobInputs,
    setApiKey,
    startJob,
    updateJobDetails,
    validateFiles,
    type AppInfo,
    type ExecutionMode,
    type JobEntry,
    type JobEvent,
    type KeyStatus,
    type ModelItem,
    type ModelPricingOverview,
    type ProviderId,
    type ProviderSpec,
    type ReusedInputs,
  } from './lib/api';
  import {
    DEFAULT_NAME_MODEL,
    NAME_SOURCE_CHARS,
    NAME_THINK_LEVELS,
    formatDefaultLabel,
    loadNamingSettings,
    saveNamingSettings,
  } from './lib/naming';
  import { basenameOf, statusLabel, statusTone } from './lib/status';

  type TabId = 'new' | 'jobs' | 'settings';

  const DEMO_MARKDOWN = `### Beispiel-Antwort (Vorschau)

So werden LLM-Antworten in **AI Batch Rusty UI** dargestellt – mit GFM-Tabellen, Syntax-Highlighting und **Kopieren**-Button an jeder Code-Box:

| Baustein | Status | Hinweis |
|---|---|---|
| \`aibui-core\` | **Bereit (M2)** | Modelle, Preise, \`prices.toml\`, SQLite, HTTP, Datei-Cache, Gemini, JobRunner |
| OpenAI- & Claude-Provider | Geplant (#4 / #5) | Docken an \`DefaultProviderFactory\` an |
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
    label: 'Vorschau: Rich-Markdown & Artefakt-Karten',
    file_stem: 'Vorschau- Rich-Markdown & Artefakt-Karten',
    model: 'gemini-4-carbon',
    files: ['architektur.pdf'],
    file_paths: [],
    prompts: { 'prompt-1': 'Zeige die geplante Architektur und einen Beispiel-Codeblock.' },
    system: '',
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
        usage: { input: 1450, cached: 800, thinking: 120, output: 340, tool: 0 },
        error: null,
        secs: null,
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
  let selectedFiles = $state<string[]>([]);
  let fileProblems = $state<string[]>([]);
  let jobLabel = $state('');
  let systemPrompt = $state('Antworte präzise auf Deutsch mit klaren Überschriften.');
  let promptsText = $state('Fasse die Kernaussagen zusammen.\n---\nListe offene Risiken als Tabelle auf.');
  let selectedEffort = $state('Standard');
  let maxOutputTokens = $state(32768);
  let enablePromptCache = $state(false);
  let enableCodeExecution = $state(false);
  let starting = $state(false);
  let lastSubmittedName = $state<string | null>(null);
  let submitStatus = $state<{ kind: 'ok' | 'err' | 'warn'; text: string } | null>(null);

  const initialNaming = loadNamingSettings();

  // Seitenleiste: Auto-Naming-Einstellungen (im WebView-localStorage gespeichert)
  let autoName = $state(initialNaming.autoName);
  let nameModel = $state(initialNaming.nameModel);
  let nameThink = $state(initialNaming.nameThink);

  // Live-Zustände aus Tauri-Events
  let jobProgress = $state<Record<string, string>>({});
  let pollErrors = $state<Record<string, PollErrorInfo>>({});

  // Tab „Jobs & Ergebnisse“
  let searchQuery = $state('');
  let storedJobs = $state<JobEntry[]>([]);
  let totalJobCount = $state(0);
  let selectedJobName = $state<string>(DEMO_JOB.name);
  let jobActionBusy = $state(false);
  let jobActionMessage = $state<{ kind: 'ok' | 'err' | 'warn'; text: string } | null>(null);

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
  const geminiKeyConfigured = $derived(
    Boolean(keyStatuses.find((k) => k.provider === 'gemini')?.configured),
  );
  const namingActive = $derived(autoName && geminiKeyConfigured);
  const nameThinkLevels = $derived(appInfo?.name_think_levels ?? NAME_THINK_LEVELS);
  const nameSourceChars = $derived(appInfo?.name_source_chars ?? NAME_SOURCE_CHARS);
  const defaultNameModelPlaceholder = $derived(appInfo?.default_name_model ?? DEFAULT_NAME_MODEL);
  const hasCustomEffort = $derived(
    selectedEffort !== 'Standard' && !(currentModel?.efforts ?? []).includes(selectedEffort),
  );
  const promptCount = $derived(
    promptsText
      .split(/^\s*---\s*$/m)
      .map((p) => p.trim())
      .filter(Boolean).length,
  );
  const unreadyHint = $derived.by(() => {
    if (!currentProvider || currentProvider.batch_ready) return '';
    if (currentProvider.provider === 'openai') {
      return 'Der OpenAI-Provider ist noch nicht angebunden (folgt mit Issue #4).';
    }
    if (currentProvider.provider === 'claude') {
      return 'Der Claude-Provider ist noch nicht angebunden (folgt mit Issue #5).';
    }
    return `${currentProvider.display_name} ist noch nicht angebunden.`;
  });
  const canStart = $derived(
    Boolean(currentProvider?.batch_ready) &&
      Boolean(currentKeyStatus?.configured) &&
      fileProblems.length === 0 &&
      promptCount > 0 &&
      !starting,
  );
  const defaultLabelPlaceholder = $derived(
    formatDefaultLabel(selectedProvider, selectedMode, Boolean(currentProvider?.has_background)),
  );
  const nameFieldPlaceholder = $derived(
    namingActive ? 'automatisch aus dem Prompt' : defaultLabelPlaceholder,
  );
  const hasActiveSearch = $derived(searchQuery.trim().length > 0);
  const noSearchMatches = $derived(hasActiveSearch && storedJobs.length === 0);
  const isShowingDemo = $derived(!hasActiveSearch && storedJobs.length === 0);
  const visibleJobs = $derived(
    storedJobs.length > 0 ? storedJobs : hasActiveSearch ? [] : [DEMO_JOB],
  );
  const selectedJob = $derived(
    visibleJobs.find((j) => j.name === selectedJobName) ?? visibleJobs[0] ?? null,
  );
  const lastSubmittedProgress = $derived(
    lastSubmittedName ? jobProgress[lastSubmittedName] : undefined,
  );

  $effect(() => {
    saveNamingSettings({ autoName, nameModel, nameThink });
  });

  function omitKeys<T>(record: Record<string, T>, ...keys: (string | null | undefined)[]): Record<string, T> {
    const next = { ...record };
    for (const key of keys) {
      if (key) delete next[key];
    }
    return next;
  }

  async function refreshProviderData(provider: ProviderId, validateCurrentFiles = true) {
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
    if (validateCurrentFiles) {
      fileProblems = await validateFiles(provider, selectedFiles.map(basenameOf));
    }
  }

  async function refreshJobs() {
    const activeQuery = searchQuery.trim();
    const rows = await listJobs(searchQuery);
    storedJobs = rows;
    if (!activeQuery) {
      totalJobCount = rows.length;
    }
    if (rows.length > 0 && !rows.some((j) => j.name === selectedJobName)) {
      selectedJobName = rows[0].name;
    } else if (rows.length === 0 && !activeQuery) {
      selectedJobName = DEMO_JOB.name;
    }
  }

  async function refreshJobsKeeping(targetName: string) {
    const activeQuery = searchQuery.trim();
    const rows = await listJobs(searchQuery);
    if (activeQuery && !rows.some((j) => j.name === targetName)) {
      searchQuery = '';
      const all = await listJobs('');
      storedJobs = all;
      totalJobCount = all.length;
      if (all.some((j) => j.name === targetName)) {
        selectedJobName = targetName;
      } else if (all.length > 0) {
        selectedJobName = all[0].name;
      }
      return;
    }
    storedJobs = rows;
    if (!activeQuery) {
      totalJobCount = rows.length;
    }
    if (rows.some((j) => j.name === targetName)) {
      selectedJobName = targetName;
    } else if (rows.length > 0 && !rows.some((j) => j.name === selectedJobName)) {
      selectedJobName = rows[0].name;
    } else if (rows.length === 0 && !activeQuery) {
      selectedJobName = DEMO_JOB.name;
    }
  }

  async function handleJobEvent(event: JobEvent) {
    if (event.kind === 'progress') {
      jobProgress = { ...jobProgress, [event.name]: event.step };
      return;
    }
    if (event.kind === 'poll_error') {
      pollErrors = {
        ...pollErrors,
        [event.name]: { errors: event.errors, gave_up: event.gave_up, message: event.message },
      };
      return;
    }
    if (event.kind === 'label_chosen') {
      const isLast =
        event.name === lastSubmittedName ||
        (event.previous_name !== null && event.previous_name === lastSubmittedName);
      if (isLast) {
        if (event.warning) {
          submitStatus = {
            kind: 'warn',
            text: `${event.warning} Der Eintrag heißt „${event.label}“. Im Tab „Jobs & Ergebnisse“ lässt sich der Name ändern.`,
          };
        } else if (event.generated) {
          submitStatus = {
            kind: 'ok',
            text: `Job gestartet. Name aus dem Prompt erzeugt: „${event.label}“. Im Tab „Jobs & Ergebnisse“ lässt er sich ändern.`,
          };
        }
      }
      return;
    }
    if (event.kind === 'updated') {
      if (event.status !== 'submitting') {
        jobProgress = omitKeys(jobProgress, event.name, event.previous_name);
      }
      pollErrors = omitKeys(pollErrors, event.name, event.previous_name);
      let keepTarget: string | null = null;
      if (event.previous_name && selectedJobName === event.previous_name) {
        selectedJobName = event.name;
        keepTarget = event.name;
      }
      if (event.previous_name && lastSubmittedName === event.previous_name) {
        lastSubmittedName = event.name;
      }
      if (keepTarget) {
        await refreshJobsKeeping(keepTarget);
      } else {
        await refreshJobs();
      }
      return;
    }
    if (event.kind === 'removed') {
      jobProgress = omitKeys(jobProgress, event.name);
      pollErrors = omitKeys(pollErrors, event.name);
      await refreshJobs();
    }
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;

    void (async () => {
      const [info, specs, keys] = await Promise.all([
        getAppInfo(),
        listProviders(),
        getApiKeyStatuses(),
      ]);
      if (disposed) return;
      appInfo = info;
      providers = specs;
      keyStatuses = keys;
      await refreshProviderData(selectedProvider);
      await refreshJobs();
      const stop = await onJobEvent((event) => {
        void handleJobEvent(event);
      });
      if (disposed) {
        stop();
      } else {
        unlisten = stop;
      }
    })();

    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  async function onProviderChange(provider: ProviderId) {
    selectedProvider = provider;
    submitStatus = null;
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

  async function onFilesChange(next: string[]) {
    selectedFiles = next;
    fileProblems = await validateFiles(selectedProvider, next.map(basenameOf));
  }

  async function onStartJob() {
    submitStatus = null;
    starting = true;
    try {
      const placeholder = await startJob({
        provider: selectedProvider,
        mode: selectedMode,
        model: selectedModel,
        label: jobLabel,
        file_paths: selectedFiles,
        system: systemPrompt,
        prompts_text: promptsText,
        think: selectedEffort,
        max_out: Number(maxOutputTokens),
        cache: enablePromptCache,
        code: enableCodeExecution,
        auto_name: autoName,
        name_model: nameModel,
        name_think: nameThink,
      });
      lastSubmittedName = placeholder;
      selectedJobName = placeholder;
      jobLabel = '';
      searchQuery = '';
      submitStatus = {
        kind: 'ok',
        text: 'Job gestartet. Der Status wird alle 10 Sekunden im Hintergrund geprüft – Tabwechsel unterbrechen nichts.',
      };
      await refreshJobs();
    } catch (err) {
      submitStatus = { kind: 'err', text: String(err) };
    } finally {
      starting = false;
    }
  }

  async function applyReusedInputs(reused: ReusedInputs) {
    selectedProvider = reused.provider;
    await refreshProviderData(reused.provider, false);
    selectedMode = reused.mode;
    if (reused.model && !models.some((m) => m.name === reused.model)) {
      models = [...models, { name: reused.model, best: false, custom: true, efforts: [] }];
    }
    selectedModel = reused.model || selectedModel;
    pricing = selectedModel ? await getModelPricing(reused.provider, selectedModel) : null;
    selectedEffort = reused.think || 'Standard';
    maxOutputTokens = reused.max_out;
    systemPrompt = reused.system;
    promptsText = reused.prompts_text;
    enablePromptCache = reused.cache;
    enableCodeExecution = reused.code;
    selectedFiles = reused.file_paths;
    fileProblems = await validateFiles(reused.provider, reused.file_paths.map(basenameOf));
    jobLabel = '';
    submitStatus = { kind: 'ok', text: reused.note };
    activeTab = 'new';
  }

  async function onCancelJob(name: string) {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      await cancelJob(name);
      jobActionMessage = {
        kind: 'warn',
        text: 'Abbruch angefordert. Der Status wird aktualisiert.',
      };
      await refreshJobs();
    } catch (err) {
      jobActionMessage = { kind: 'err', text: String(err) };
    } finally {
      jobActionBusy = false;
    }
  }

  async function onDeleteJob(name: string) {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      await deleteJob(name);
      await refreshJobs();
    } catch (err) {
      jobActionMessage = { kind: 'err', text: String(err) };
    } finally {
      jobActionBusy = false;
    }
  }

  async function onPollJobNow(name: string) {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      await pollJobNow(name);
      pollErrors = omitKeys(pollErrors, name);
      await refreshJobs();
    } catch (err) {
      jobActionMessage = { kind: 'err', text: String(err) };
    } finally {
      jobActionBusy = false;
    }
  }

  async function onReuseJob(name: string) {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      const reused = await reuseJobInputs(name);
      await applyReusedInputs(reused);
    } catch (err) {
      jobActionMessage = { kind: 'err', text: String(err) };
    } finally {
      jobActionBusy = false;
    }
  }

  async function onContinueJob(name: string, rowKey: string) {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      const reused = await continueJobConversation(name, rowKey);
      await applyReusedInputs(reused);
    } catch (err) {
      jobActionMessage = { kind: 'err', text: String(err) };
    } finally {
      jobActionBusy = false;
    }
  }

  async function onUpdateJobDetails(name: string, label: string, description: string) {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      await updateJobDetails(name, label, description);
      await refreshJobsKeeping(name);
      jobActionMessage = { kind: 'ok', text: 'Name und Beschreibung gespeichert.' };
    } catch (err) {
      jobActionMessage = { kind: 'err', text: String(err) };
    } finally {
      jobActionBusy = false;
    }
  }

  async function onGenerateJobLabel(name: string) {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      const updated = await generateJobLabel(name, nameModel, nameThink);
      await refreshJobsKeeping(updated.name);
      jobActionMessage = {
        kind: 'ok',
        text: `Name aus dem Prompt erzeugt: „${updated.label}“.`,
      };
    } catch (err) {
      jobActionMessage = { kind: 'warn', text: String(err) };
    } finally {
      jobActionBusy = false;
    }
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
</script>

<div class="app-shell">
  <aside class="sidebar">
    <div class="brand">
      <div class="brand-badge">AB</div>
      <div>
        <h1>AI Batch Rusty UI</h1>
        <span>Ubuntu 26.04 · Wayland · M2</span>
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
            {item.name}{item.best ? ' ★' : ''}{item.custom ? ' (eigen)' : ''}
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

    <details class="card sidebar-details" open>
      <summary>Namen der Einträge</summary>
      <label class="checkbox-row">
        <input id="auto-name-checkbox" type="checkbox" bind:checked={autoName} />
        <span>Name aus dem Prompt erzeugen</span>
      </label>
      <div class="field">
        <label for="name-model-input">Modell für die Namen</label>
        <input
          id="name-model-input"
          type="text"
          placeholder={defaultNameModelPlaceholder}
          bind:value={nameModel}
        />
      </div>
      <div class="field">
        <label for="name-think-select">Denktiefe für die Namen</label>
        <select id="name-think-select" bind:value={nameThink}>
          {#each nameThinkLevels as level (level)}
            <option value={level}>{level}</option>
          {/each}
        </select>
      </div>
      {#if !geminiKeyConfigured}
        <p class="muted" style="margin: 0;">
          Ohne Gemini API-Key bekommt jeder neue Eintrag den Standardnamen.
        </p>
      {/if}
    </details>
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
        <div class="card new-request-card">
          <h2>Neue Anfrage ({currentProvider?.display_name ?? selectedProvider})</h2>
          <p class="muted" style="margin: 0;">
            Stabile Prefix-Reihenfolge: <code>[Systemanweisung] → [Dateien] → [Prompt]</code>.
            {currentProvider?.batch_window ?? ''}
          </p>

          <FilePicker
            files={selectedFiles}
            problems={fileProblems}
            providerName={currentProvider?.display_name ?? selectedProvider}
            filesHint={currentProvider?.files_hint ?? ''}
            onChange={onFilesChange}
          />

          <div class="field" style="margin-top: 14px;">
            <label for="system-input">Systemanweisung</label>
            <textarea id="system-input" rows="2" bind:value={systemPrompt}></textarea>
          </div>

          <div class="field prompt-field" style="margin-top: 14px;">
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
                {#if hasCustomEffort}
                  <option value={selectedEffort}>{selectedEffort}</option>
                {/if}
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

          <div class="field" style="margin-top: 14px;">
            <label for="job-label-input">Name (optional)</label>
            <input
              id="job-label-input"
              type="text"
              placeholder={nameFieldPlaceholder}
              bind:value={jobLabel}
            />
            {#if namingActive && selectedProvider !== 'gemini' && !jobLabel.trim()}
              <p class="muted" style="margin: 0;">
                Der Name wird mit Gemini erzeugt: Ein Auszug der Prompts (höchstens {nameSourceChars}
                Zeichen, ohne Dateien) geht dafür an Google, auch bei einem
                {currentProvider?.display_name ?? selectedProvider}-Lauf. Abschalten: Seitenleiste,
                „Namen der Einträge“.
              </p>
            {/if}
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
            <button type="button" class="btn primary" disabled={!canStart} onclick={onStartJob}>
              {starting
                ? 'Startet …'
                : selectedMode === 'background'
                  ? 'Im Hintergrund starten'
                  : 'Batch starten'}
            </button>
            {#if lastSubmittedName && lastSubmittedProgress}
              <span class="muted">{lastSubmittedProgress}</span>
            {/if}
          </div>

          {#if unreadyHint}
            <div class="notice warn" style="margin-top: 12px;">{unreadyHint}</div>
          {:else if currentProvider && !currentKeyStatus?.configured}
            <div class="notice warn" style="margin-top: 12px;">
              Für {currentProvider.display_name} ist kein API-Key hinterlegt. Trage ihn im Tab
              „Import & Einstellungen“ ein oder setze <code>{currentProvider.env_var_name}</code>.
            </div>
          {/if}

          {#if submitStatus}
            <div class={['notice', submitStatus.kind]} style="margin-top: 12px;">
              {submitStatus.text}
            </div>
          {/if}
        </div>
      {:else if activeTab === 'jobs'}
        <div class="jobs-layout">
          <div class="card jobs-list-card">
            <h3>Verlauf</h3>
            <div class="field" style="margin-bottom: 10px;">
              <input
                type="text"
                placeholder="Suchen (Name, Beschreibung, Prompt, Modell, Datei, ID)…"
                bind:value={searchQuery}
                oninput={refreshJobs}
              />
            </div>
            {#if hasActiveSearch}
              <p class="muted" style="margin: 0 0 10px;">
                Treffer: {storedJobs.length} von {Math.max(totalJobCount, storedJobs.length)} Einträgen.
              </p>
            {/if}
            <div class="jobs-list-scroll">
              {#each visibleJobs as job (job.name)}
                <button
                  type="button"
                  class={['job-item', { selected: selectedJob?.name === job.name }]}
                  onclick={() => {
                    selectedJobName = job.name;
                    jobActionMessage = null;
                  }}
                >
                  <strong>{job.label || job.name}</strong>
                  <span class="row" style="justify-content: space-between; width: 100%;">
                    <span class="muted">{job.model}</span>
                    <span class={['badge', statusTone(job.status)]}>{statusLabel(job.status)}</span>
                  </span>
                </button>
              {/each}
              {#if noSearchMatches}
                <div class="notice" style="margin-top: 0;">
                  <p style="margin: 0 0 8px;">
                    Kein Eintrag passt zu „{searchQuery.trim()}“.
                  </p>
                  <button
                    type="button"
                    class="btn"
                    onclick={() => {
                      searchQuery = '';
                      void refreshJobs();
                    }}
                  >
                    Suche zurücksetzen
                  </button>
                </div>
              {:else if isShowingDemo}
                <p class="muted" style="margin: 2px 0 0;">
                  Noch keine Einträge in SQLite – starte einen Lauf oder importiere eine bestehende
                  <code>batch_jobs.json</code> im Tab „Import & Einstellungen“.
                </p>
              {/if}
            </div>
          </div>

          <div class="card job-detail-card">
            {#if selectedJob}
              <JobDetail
                job={selectedJob}
                isDemo={isShowingDemo}
                progressStep={jobProgress[selectedJob.name]}
                pollError={pollErrors[selectedJob.name]}
                actionBusy={jobActionBusy}
                actionMessage={jobActionMessage}
                {geminiKeyConfigured}
                onCancel={onCancelJob}
                onDelete={onDeleteJob}
                onPollNow={onPollJobNow}
                onReuse={onReuseJob}
                onContinue={onContinueJob}
                onUpdateDetails={onUpdateJobDetails}
                onGenerateLabel={onGenerateJobLabel}
              />
            {:else if noSearchMatches}
              <p class="muted" style="margin: 0;">
                Kein Eintrag passt zu „{searchQuery.trim()}“. Passe den Suchbegriff an oder setze
                die Suche zurück.
              </p>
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
