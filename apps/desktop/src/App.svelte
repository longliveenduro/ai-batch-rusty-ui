<script lang="ts">
  import { onMount } from 'svelte';
  import JobDetail, { type PollErrorInfo } from './lib/JobDetail.svelte';
  import JobList from './lib/JobList.svelte';
  import LiveChatView from './lib/LiveChatView.svelte';
  import NewJobForm from './lib/NewJobForm.svelte';
  import SettingsPanel from './lib/SettingsPanel.svelte';
  import Sidebar from './lib/Sidebar.svelte';
  import {
    cancelJob,
    cancelLiveChat,
    continueJobConversation,
    deleteApiKey,
    deleteJob,
    exportJobMarkdown,
    generateJobLabel,
    getApiKeyStatuses,
    getAppInfo,
    getJob,
    getModelPricing,
    importLegacyJobs,
    listJobs,
    listModels,
    listProviders,
    onJobEvent,
    onLiveChatEvent,
    pollJobNow,
    prepareLiveChatFromRow,
    reuseJobInputs,
    sendLiveChatMessage,
    setApiKey,
    startJob,
    updateJobDetails,
    validateFiles,
    type AppInfo,
    type ExecutionMode,
    type JobEntry,
    type JobEvent,
    type KeyStatus,
    type LiveChatEvent,
    type LiveChatSeed,
    type ModelItem,
    type ModelPricingOverview,
    type ProviderId,
    type ProviderSpec,
    type ReusedInputs,
  } from './lib/api';
  import { DEMO_JOB } from './lib/demo';
  import {
    STANDARD_EFFORT,
    buildLabelChosenNotice,
    defaultEffortForModel,
    defaultMaxOutputTokens,
    matchesSubmittedJob,
    omitKeys,
    resolveSelectedJobName,
    type SettingsNotice,
    type StatusMessage,
  } from './lib/jobState';
  import {
    applyLiveChatEvent,
    bindStartedTurn,
    emptyLiveChatSnapshot,
    failPendingTurn,
    replayLiveChatEvents,
    startPendingTurn,
    toSeedTurns,
    turnsFromJob,
    turnsFromSeed,
    type LiveChatSnapshot,
  } from './lib/liveChatState';
  import {
    DEFAULT_NAME_MODEL,
    NAME_SOURCE_CHARS,
    NAME_THINK_LEVELS,
    loadNamingSettings,
    saveNamingSettings,
  } from './lib/naming';
  import { basenameOf } from './lib/status';

  type TabId = 'new' | 'live_chat' | 'jobs' | 'settings';

  let activeTab = $state<TabId>('new');
  let appInfo = $state<AppInfo | null>(null);
  let providers = $state<ProviderSpec[]>([]);
  let selectedProvider = $state<ProviderId>('gemini');
  let selectedMode = $state<ExecutionMode>('batch');
  let lastBatchMode = $state<'batch' | 'background'>('batch');
  let models = $state<ModelItem[]>([]);
  let selectedModel = $state('');
  let pricing = $state<ModelPricingOverview | null>(null);
  let keyStatuses = $state<KeyStatus[]>([]);

  // Formular „Neue Anfrage“
  let selectedFiles = $state<string[]>([]);
  let fileProblems = $state<string[]>([]);
  let jobLabel = $state('');
  let systemPrompt = $state('');
  let promptsText = $state('');
  let selectedEffort = $state(STANDARD_EFFORT);
  let maxOutputTokens = $state(32768);
  let enablePromptCache = $state(false);
  let enableCodeExecution = $state(false);
  let starting = $state(false);
  let lastSubmittedName = $state<string | null>(null);
  let submitStatus = $state<StatusMessage | null>(null);

  // Seitenleiste: Auto-Naming-Einstellungen (im WebView-localStorage gespeichert)
  const initialNaming = loadNamingSettings();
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
  let jobActionMessage = $state<StatusMessage | null>(null);

  // Live-Chat-Zustand
  let liveChat = $state<LiveChatSnapshot>(emptyLiveChatSnapshot());
  let liveChatDraft = $state('');
  let awaitingLiveStart = false;
  let pendingLiveEvents: LiveChatEvent[] = [];

  // Tab „Import & Einstellungen“
  let settingsMessage = $state<SettingsNotice | null>(null);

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
  const nameThinkLevels = $derived(appInfo?.name_think_levels ?? NAME_THINK_LEVELS);
  const nameSourceChars = $derived(appInfo?.name_source_chars ?? NAME_SOURCE_CHARS);
  const defaultNameModelPlaceholder = $derived(appInfo?.default_name_model ?? DEFAULT_NAME_MODEL);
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

  function applyMaxOutputTokens(spec: ProviderSpec | undefined, mode: ExecutionMode) {
    const nextLimit = defaultMaxOutputTokens(spec, mode);
    if (nextLimit !== null) {
      maxOutputTokens = nextLimit;
    }
  }

  function pickDefaultModel(loadedModels: ModelItem[]): string {
    const best = loadedModels.find((m) => m.best) ?? loadedModels[0];
    return best?.name ?? '';
  }

  function applyProviderMode(spec: ProviderSpec | undefined) {
    if (spec && !spec.supported_modes.includes(selectedMode)) {
      selectedMode = 'batch';
    }
    applyMaxOutputTokens(spec, selectedMode);
  }

  async function refreshProviderData(provider: ProviderId, validateCurrentFiles = true) {
    models = await listModels(provider);
    selectedModel = pickDefaultModel(models);
    selectedEffort = defaultEffortForModel(models, selectedModel);
    applyProviderMode(providers.find((p) => p.provider === provider));

    pricing = selectedModel ? await getModelPricing(provider, selectedModel) : null;
    if (validateCurrentFiles) {
      fileProblems = await validateFiles(provider, selectedFiles.map(basenameOf));
    }
  }

  function applyJobListState(rows: JobEntry[], activeQuery: string, preferredName?: string) {
    storedJobs = rows;
    if (!activeQuery) {
      totalJobCount = rows.length;
    }
    selectedJobName = resolveSelectedJobName(
      rows,
      selectedJobName,
      activeQuery,
      DEMO_JOB.name,
      preferredName,
    );
  }

  async function refreshJobs() {
    const activeQuery = searchQuery.trim();
    const rows = await listJobs(searchQuery);
    applyJobListState(rows, activeQuery);
  }

  async function refreshJobsKeeping(targetName: string) {
    const activeQuery = searchQuery.trim();
    const rows = await listJobs(searchQuery);
    if (activeQuery && !rows.some((j) => j.name === targetName)) {
      searchQuery = '';
      const all = await listJobs('');
      applyJobListState(all, '', targetName);
      return;
    }
    applyJobListState(rows, activeQuery, targetName);
  }

  function handleLabelChosenEvent(event: Extract<JobEvent, { kind: 'label_chosen' }>) {
    if (!matchesSubmittedJob(event, lastSubmittedName)) return;
    const notice = buildLabelChosenNotice(event);
    if (notice) {
      submitStatus = notice;
    }
  }

  async function handleUpdatedEvent(event: Extract<JobEvent, { kind: 'updated' }>) {
    if (event.status !== 'submitting') {
      jobProgress = omitKeys(jobProgress, event.name, event.previous_name);
    }
    pollErrors = omitKeys(pollErrors, event.name, event.previous_name);

    const renamedSelection = Boolean(event.previous_name && selectedJobName === event.previous_name);
    if (renamedSelection) {
      selectedJobName = event.name;
    }
    if (event.previous_name && lastSubmittedName === event.previous_name) {
      lastSubmittedName = event.name;
    }
    await (renamedSelection ? refreshJobsKeeping(event.name) : refreshJobs());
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
      handleLabelChosenEvent(event);
      return;
    }
    if (event.kind === 'updated') {
      await handleUpdatedEvent(event);
      return;
    }
    if (event.kind === 'removed') {
      jobProgress = omitKeys(jobProgress, event.name);
      pollErrors = omitKeys(pollErrors, event.name);
      await refreshJobs();
    }
  }

  function handleLiveChatEvent(event: LiveChatEvent) {
    if (awaitingLiveStart) {
      pendingLiveEvents.push(event);
      return;
    }
    liveChat = applyLiveChatEvent(liveChat, event);
  }

  async function subscribeEvents(isDisposed: () => boolean): Promise<(() => void) | undefined> {
    const [stopJobs, stopChat] = await Promise.all([
      onJobEvent((event) => void handleJobEvent(event)),
      onLiveChatEvent(handleLiveChatEvent),
    ]);
    const stopAll = () => {
      stopJobs();
      stopChat();
    };
    if (isDisposed()) {
      stopAll();
      return undefined;
    }
    return stopAll;
  }

  async function loadInitialData(isDisposed: () => boolean): Promise<(() => void) | undefined> {
    const [info, specs, keys] = await Promise.all([
      getAppInfo(),
      listProviders(),
      getApiKeyStatuses(),
    ]);
    if (isDisposed()) return undefined;
    appInfo = info;
    providers = specs;
    keyStatuses = keys;
    await refreshProviderData(selectedProvider);
    await refreshJobs();
    return subscribeEvents(isDisposed);
  }

  onMount(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;

    void loadInitialData(() => disposed).then((stop) => {
      unlisten = stop;
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  });

  async function onProviderChange(provider: ProviderId) {
    selectedProvider = provider;
    submitStatus = null;
    if (liveChat.sessionId && !liveChat.streaming) {
      liveChat = emptyLiveChatSnapshot();
      jobLabel = '';
    }
    await refreshProviderData(provider);
  }

  async function onModelChange(model: string) {
    selectedModel = model;
    selectedEffort = defaultEffortForModel(models, model);
    if (selectedModel) {
      pricing = await getModelPricing(selectedProvider, selectedModel);
    }
  }

  function onModeChange(mode: ExecutionMode) {
    selectedMode = mode;
    if (mode === 'live_chat') {
      activeTab = 'live_chat';
    } else {
      lastBatchMode = mode;
      if (activeTab === 'live_chat') activeTab = 'new';
    }
    applyMaxOutputTokens(currentProvider ?? undefined, mode);
  }

  function enterLiveChatTab() {
    if (selectedMode === 'live_chat') return;
    selectedMode = 'live_chat';
    applyMaxOutputTokens(currentProvider ?? undefined, 'live_chat');
  }

  function leaveLiveChatToNew() {
    if (selectedMode !== 'live_chat') return;
    selectedMode = currentProvider?.has_background ? lastBatchMode : 'batch';
    applyMaxOutputTokens(currentProvider ?? undefined, selectedMode);
  }

  function selectTab(tab: TabId) {
    activeTab = tab;
    if (tab === 'live_chat') enterLiveChatTab();
    if (tab === 'new') leaveLiveChatToNew();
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

  async function syncProviderAndModel(provider: ProviderId, modelName: string) {
    selectedProvider = provider;
    await refreshProviderData(provider, false);
    if (modelName && !models.some((m) => m.name === modelName)) {
      models = [
        ...models,
        { name: modelName, best: false, custom: true, efforts: [], default_effort: null },
      ];
    }
    selectedModel = modelName || selectedModel;
    pricing = selectedModel ? await getModelPricing(provider, selectedModel) : null;
  }

  async function applyReusedInputs(reused: ReusedInputs) {
    await syncProviderAndModel(reused.provider, reused.model);
    selectedMode = reused.mode === 'live_chat' ? 'batch' : reused.mode;
    selectedEffort = reused.think || defaultEffortForModel(models, selectedModel);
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

  async function applyLiveChatSeed(seed: LiveChatSeed) {
    await syncProviderAndModel(seed.provider, seed.model);
    selectedMode = 'live_chat';
    selectedEffort = seed.think || defaultEffortForModel(models, selectedModel);
    maxOutputTokens = seed.max_out;
    systemPrompt = seed.system;
    jobLabel = seed.label;
    selectedFiles = seed.file_paths;
    fileProblems = await validateFiles(seed.provider, seed.file_paths.map(basenameOf));
    liveChat = {
      sessionId: null,
      turns: turnsFromSeed(seed),
      streaming: false,
      progress: '',
      notice: { kind: 'ok', text: seed.note },
    };
    liveChatDraft = '';
    activeTab = 'live_chat';
  }

  async function openLiveChatJob(entry: JobEntry) {
    await syncProviderAndModel(entry.provider, entry.model);
    selectedMode = 'live_chat';
    selectedEffort = entry.think || defaultEffortForModel(models, selectedModel);
    maxOutputTokens = entry.max_out || defaultMaxOutputTokens(currentProvider ?? undefined, 'live_chat') || 32768;
    systemPrompt = entry.system;
    jobLabel = entry.label;
    selectedFiles = entry.file_paths;
    fileProblems = await validateFiles(entry.provider, entry.file_paths.map(basenameOf));
    liveChat = {
      sessionId: entry.name,
      turns: turnsFromJob(entry),
      streaming: false,
      progress: '',
      notice: null,
    };
    liveChatDraft = '';
    activeTab = 'live_chat';
  }

  function flushPendingLiveEvents(pendingKey: string, sessionId: string, rowKey: string) {
    const queued = pendingLiveEvents;
    awaitingLiveStart = false;
    pendingLiveEvents = [];
    const bound = bindStartedTurn(liveChat, pendingKey, sessionId, rowKey);
    liveChat = replayLiveChatEvents(bound, queued);
  }

  async function onSendLiveChat() {
    const prompt = liveChatDraft.trim();
    if (!prompt || liveChat.streaming) return;
    const pendingKey = `pending-${liveChat.turns.length + 1}`;
    const seedTurns = liveChat.sessionId ? [] : toSeedTurns(liveChat.turns);
    liveChatDraft = '';
    awaitingLiveStart = true;
    pendingLiveEvents = [];
    liveChat = startPendingTurn(liveChat, pendingKey, prompt, selectedModel);
    try {
      const started = await sendLiveChatMessage({
        session_id: liveChat.sessionId,
        provider: selectedProvider,
        model: selectedModel,
        label: jobLabel,
        system: systemPrompt,
        file_paths: selectedFiles,
        think: selectedEffort,
        max_out: Number(maxOutputTokens),
        seed_turns: seedTurns,
        prompt,
      });
      flushPendingLiveEvents(pendingKey, started.session_id, started.row_key);
      await refreshJobs();
    } catch (err) {
      awaitingLiveStart = false;
      pendingLiveEvents = [];
      liveChat = failPendingTurn(liveChat, pendingKey, String(err));
      liveChatDraft = prompt;
    }
  }

  async function onCancelLiveChat() {
    if (!liveChat.sessionId) return;
    try {
      await cancelLiveChat(liveChat.sessionId);
    } catch (err) {
      liveChat = { ...liveChat, notice: { kind: 'err', text: String(err) } };
    }
  }

  function onNewLiveChat() {
    liveChat = emptyLiveChatSnapshot();
    liveChatDraft = '';
    jobLabel = '';
  }

  async function runJobAction(action: () => Promise<void>, errorKind: 'err' | 'warn' = 'err') {
    jobActionBusy = true;
    jobActionMessage = null;
    try {
      await action();
    } catch (err) {
      jobActionMessage = { kind: errorKind, text: String(err) };
    } finally {
      jobActionBusy = false;
    }
  }

  const onCancelJob = (name: string) =>
    runJobAction(async () => {
      await cancelJob(name);
      jobActionMessage = {
        kind: 'warn',
        text: 'Abbruch angefordert. Der Status wird aktualisiert.',
      };
      await refreshJobs();
    });

  const onDeleteJob = (name: string) =>
    runJobAction(async () => {
      await deleteJob(name);
      await refreshJobs();
    });

  const onPollJobNow = (name: string) =>
    runJobAction(async () => {
      await pollJobNow(name);
      pollErrors = omitKeys(pollErrors, name);
      await refreshJobs();
    });

  const onReuseJob = (name: string) =>
    runJobAction(async () => {
      await applyReusedInputs(await reuseJobInputs(name));
    });

  const onContinueJob = (name: string, rowKey: string) =>
    runJobAction(async () => {
      await applyReusedInputs(await continueJobConversation(name, rowKey));
    });

  const onStartLiveChatFromRow = (name: string, rowKey: string) =>
    runJobAction(async () => {
      await applyLiveChatSeed(await prepareLiveChatFromRow(name, rowKey));
    });

  const onOpenLiveChatSession = (name: string) =>
    runJobAction(async () => {
      await openLiveChatJob(await getJob(name));
    });

  const onUpdateJobDetails = (name: string, label: string, description: string) =>
    runJobAction(async () => {
      await updateJobDetails(name, label, description);
      await refreshJobsKeeping(name);
      jobActionMessage = { kind: 'ok', text: 'Name und Beschreibung gespeichert.' };
    });

  const onGenerateJobLabel = (name: string) =>
    runJobAction(async () => {
      const updated = await generateJobLabel(name, nameModel, nameThink);
      await refreshJobsKeeping(updated.name);
      jobActionMessage = {
        kind: 'ok',
        text: `Name aus dem Prompt erzeugt: „${updated.label}“.`,
      };
    }, 'warn');

  const onExportJobMarkdown = (name: string, fileStem: string) =>
    runJobAction(async () => {
      const targetPath = await exportJobMarkdown(name, fileStem);
      if (targetPath) {
        jobActionMessage = {
          kind: 'ok',
          text: `Markdown exportiert: ${basenameOf(targetPath)}`,
        };
      }
    });

  function onResetSearch() {
    searchQuery = '';
    void refreshJobs();
  }

  function onSelectJob(name: string) {
    selectedJobName = name;
    jobActionMessage = null;
  }

  async function onSaveKey(provider: ProviderId, value: string): Promise<boolean> {
    settingsMessage = null;
    try {
      await setApiKey(provider, value);
      keyStatuses = await getApiKeyStatuses();
      settingsMessage = { kind: 'ok', text: 'API-Key sicher im Schlüsselbund gespeichert.' };
      return true;
    } catch (err) {
      settingsMessage = { kind: 'err', text: String(err) };
      return false;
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

  async function onImportLegacy(path: string) {
    settingsMessage = null;
    try {
      const report = await importLegacyJobs(path);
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
  <Sidebar
    {providers}
    {selectedProvider}
    {currentProvider}
    {selectedMode}
    {models}
    {selectedModel}
    {pricing}
    pricesAsOf={appInfo?.prices_as_of ?? null}
    {currentKeyStatus}
    {nameThinkLevels}
    {defaultNameModelPlaceholder}
    {geminiKeyConfigured}
    bind:autoName
    bind:nameModel
    bind:nameThink
    {onProviderChange}
    {onModeChange}
    {onModelChange}
  />

  <main class="main">
    <header class="topbar">
      <nav class="tabs">
        <button
          type="button"
          class={['tab-btn', { active: activeTab === 'new' }]}
          onclick={() => selectTab('new')}
        >
          Neue Anfrage
        </button>
        <button
          type="button"
          class={['tab-btn', { active: activeTab === 'live_chat' }]}
          onclick={() => selectTab('live_chat')}
        >
          Live-Chat
        </button>
        <button
          type="button"
          class={['tab-btn', { active: activeTab === 'jobs' }]}
          onclick={() => selectTab('jobs')}
        >
          Jobs & Ergebnisse
        </button>
        <button
          type="button"
          class={['tab-btn', { active: activeTab === 'settings' }]}
          onclick={() => selectTab('settings')}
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

    <section
      class={[
        'content',
        { 'content-jobs': activeTab === 'jobs', 'content-live-chat': activeTab === 'live_chat' },
      ]}
    >
      {#if appInfo && appInfo.price_problems.length > 0}
        <div class="notice warn">
          <strong>Hinweise zu <code>prices.toml</code>:</strong>
          <ul>
            {#each appInfo.price_problems as prob, index (index)}
              <li>{prob}</li>
            {/each}
          </ul>
        </div>
      {/if}

      {#if activeTab === 'new'}
        <NewJobForm
          {selectedProvider}
          {currentProvider}
          {currentModel}
          {currentKeyStatus}
          {selectedMode}
          {selectedFiles}
          {fileProblems}
          effortsAsOf={appInfo?.efforts_as_of ?? '18.12.2026'}
          {autoName}
          {geminiKeyConfigured}
          {nameSourceChars}
          {starting}
          {lastSubmittedProgress}
          {submitStatus}
          bind:jobLabel
          bind:systemPrompt
          bind:promptsText
          bind:selectedEffort
          bind:maxOutputTokens
          bind:enablePromptCache
          bind:enableCodeExecution
          {onFilesChange}
          {onStartJob}
        />
      {:else if activeTab === 'live_chat'}
        <LiveChatView
          {selectedProvider}
          {currentProvider}
          {currentModel}
          {currentKeyStatus}
          {selectedFiles}
          {fileProblems}
          effortsAsOf={appInfo?.efforts_as_of ?? '18.12.2026'}
          snapshot={liveChat}
          bind:chatLabel={jobLabel}
          bind:systemPrompt
          bind:selectedEffort
          bind:maxOutputTokens
          bind:draftMessage={liveChatDraft}
          {onFilesChange}
          onSend={onSendLiveChat}
          onCancel={onCancelLiveChat}
          onNewChat={onNewLiveChat}
        />
      {:else if activeTab === 'jobs'}
        <div class="jobs-layout">
          <JobList
            jobs={visibleJobs}
            selectedJobName={selectedJob?.name ?? null}
            bind:searchQuery
            storedCount={storedJobs.length}
            {totalJobCount}
            {hasActiveSearch}
            {noSearchMatches}
            {isShowingDemo}
            onSearchInput={refreshJobs}
            {onResetSearch}
            {onSelectJob}
          />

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
                onStartLiveChat={onStartLiveChatFromRow}
                onOpenLiveChat={onOpenLiveChatSession}
                onUpdateDetails={onUpdateJobDetails}
                onGenerateLabel={onGenerateJobLabel}
                onExportMarkdown={onExportJobMarkdown}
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
        <SettingsPanel
          {providers}
          {keyStatuses}
          {appInfo}
          {settingsMessage}
          {onSaveKey}
          {onDeleteKey}
          {onImportLegacy}
        />
      {/if}
    </section>
  </main>
</div>
