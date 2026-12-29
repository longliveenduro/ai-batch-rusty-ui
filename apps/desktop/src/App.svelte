<script lang="ts">
  import { onMount } from 'svelte';
  import JobDetail, { type PollErrorInfo } from './lib/JobDetail.svelte';
  import JobList from './lib/JobList.svelte';
  import LiveChatView from './lib/LiveChatView.svelte';
  import NewJobForm from './lib/NewJobForm.svelte';
  import SettingsPanel from './lib/SettingsPanel.svelte';
  import Sidebar from './lib/Sidebar.svelte';
  import { defaultPromptCache, promptCacheApplies, resolvePromptCache } from './lib/promptCache';
  import {
    APP_VERSION,
    cancelJob,
    cancelLiveChat,
    continueJobConversation,
    deleteApiKey,
    deleteJob,
    exportJobMarkdown,
    focusMainWindow,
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
    retryLiveChatTurn,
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
    type LiveChatSeedTurn,
    type ModelItem,
    type ModelPricingOverview,
    type ProviderId,
    type ProviderSpec,
    type ReusedInputs,
    type RowFile,
    type SendLiveChatRequest,
  } from './lib/api';
  import { DEMO_JOB } from './lib/demo';
  import {
    STANDARD_EFFORT,
    buildLabelChosenNotice,
    createSubmitNoticeGuard,
    defaultEffortForModel,
    defaultMaxOutputTokens,
    matchesSubmittedJob,
    omitKeys,
    replaceJobRowFile,
    resolveSelectedJobName,
    resolveSubmittedJobUpdate,
    shouldDismissSubmitNotice,
    type ComposerDraft,
    type NoticeDismissMode,
    type SettingsNotice,
    type StatusMessage,
    type SubmitNoticeDismissMode,
    type SubmitNoticeGuard,
  } from './lib/jobState';
  import { buildLiveChatLabelNotice } from './lib/liveChatFormat';
  import {
    activeLiveChatNoticeGuardMode,
    applyLiveChatEvent,
    bindStartedTurn,
    clearLiveChatNotice,
    createLiveChatNoticeGuard,
    emptyLiveChatSnapshot,
    failPendingTurn,
    replaceTurnFile,
    replayLiveChatEvents,
    resolveLiveChatLabelEvent,
    seedNoticeDismissMode,
    seedTurnsForNextSend,
    setLiveChatSnapshotNotice,
    shouldDismissLiveChatNotice,
    startPendingTurn,
    startRetryTurn,
    turnsFromJob,
    turnsFromSeed,
    type LiveChatDraft,
    type LiveChatNoticeGuard,
    type LiveChatSnapshot,
  } from './lib/liveChatState';
  import {
    DEFAULT_NAME_MODEL,
    NAME_SOURCE_CHARS,
    NAME_THINK_LEVELS,
    loadNamingSettings,
    saveNamingSettings,
  } from './lib/naming';
  import {
    loadNotificationSettings,
    notifyJobFinished,
    onNotificationClick,
    saveNotificationSettings,
  } from './lib/notifications';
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
  let prevCodeExecution = false;
  let fileValidationSeq = 0;
  let starting = $state(false);
  let lastSubmittedName = $state<string | null>(null);
  let submitStatus = $state<StatusMessage | null>(null);
  let submitNoticeGuard: SubmitNoticeGuard | null = null;

  // Seitenleiste: Auto-Naming-Einstellungen (im WebView-localStorage gespeichert)
  const initialNaming = loadNamingSettings();
  let autoName = $state(initialNaming.autoName);
  let nameModel = $state(initialNaming.nameModel);
  let nameThink = $state(initialNaming.nameThink);

  // Desktop-Benachrichtigungen (im WebView-localStorage gespeichert)
  const initialNotifications = loadNotificationSettings();
  let desktopNotificationsEnabled = $state(initialNotifications.enabled);

  // Live-Zustände aus Tauri-Events
  let jobProgress = $state<Record<string, string>>({});
  let pollErrors = $state<Record<string, PollErrorInfo>>({});
  let lastPolledAt = $state<Record<string, number>>({});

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
  let liveChatLabelNotice = $state<StatusMessage | null>(null);
  let liveChatLabelSessionId = $state<string | null>(null);
  let liveChatNoticeGuard: LiveChatNoticeGuard | null = null;
  let liveChatLabelGuard: LiveChatNoticeGuard | null = null;
  let awaitingLiveStart = false;
  let pendingLiveEvents: LiveChatEvent[] = [];
  let pendingLiveLabelEvents: Extract<JobEvent, { kind: 'label_chosen' }>[] = [];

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
  const hasLiveChatNoticeTarget = $derived(
    Boolean(liveChat.notice || liveChatLabelNotice || liveChatLabelSessionId),
  );

  $effect(() => {
    saveNamingSettings({ autoName, nameModel, nameThink });
  });

  $effect(() => {
    saveNotificationSettings({ enabled: desktopNotificationsEnabled });
  });

  $effect(() => {
    const codeFlag = enableCodeExecution;
    if (codeFlag === prevCodeExecution) return;
    prevCodeExecution = codeFlag;
    if (selectedFiles.length > 0) {
      void revalidateSelectedFiles(selectedProvider, selectedFiles, codeFlag);
    }
  });

  function currentComposerDraft(): ComposerDraft {
    return {
      provider: selectedProvider,
      mode: selectedMode,
      model: selectedModel,
      files: selectedFiles,
      system: systemPrompt,
      promptsText,
      effort: selectedEffort,
      maxOutputTokens,
      jobLabel,
      enablePromptCache,
      enableCodeExecution,
      autoName,
      nameModel,
      nameThink,
    };
  }

  function clearSubmitNotice() {
    submitStatus = null;
    submitNoticeGuard = null;
    lastSubmittedName = null;
  }

  function setSubmitNotice(notice: StatusMessage, mode: SubmitNoticeDismissMode) {
    submitStatus = notice;
    submitNoticeGuard = createSubmitNoticeGuard(currentComposerDraft(), mode);
  }

  $effect(() => {
    if (activeTab !== 'new' || !submitStatus) return;
    const draft = currentComposerDraft();
    if (shouldDismissSubmitNotice(submitNoticeGuard, draft)) {
      clearSubmitNotice();
    }
  });

  function currentLiveChatDraft(): LiveChatDraft {
    return {
      provider: selectedProvider,
      model: selectedModel,
      files: selectedFiles,
      system: systemPrompt,
      draftMessage: liveChatDraft,
      effort: selectedEffort,
      maxOutputTokens,
      chatLabel: jobLabel,
      enablePromptCache,
      enableCodeExecution,
      autoName,
      nameModel,
      nameThink,
    };
  }

  function clearLiveChatSnapshotNotice() {
    liveChatNoticeGuard = null;
    liveChat = clearLiveChatNotice(liveChat);
  }

  function clearLiveChatLabelNotice() {
    liveChatLabelNotice = null;
    liveChatLabelGuard = null;
    liveChatLabelSessionId = null;
  }

  function clearAllLiveChatNotices() {
    clearLiveChatSnapshotNotice();
    clearLiveChatLabelNotice();
  }

  function setLiveChatNotice(notice: StatusMessage, mode: NoticeDismissMode = 'any_change') {
    liveChat = setLiveChatSnapshotNotice(liveChat, notice);
    liveChatNoticeGuard = createLiveChatNoticeGuard(currentLiveChatDraft(), mode);
  }

  function syncLiveChatNoticeGuard(
    prevNotice: LiveChatSnapshot['notice'],
    nextNotice: LiveChatSnapshot['notice'],
  ) {
    if (!nextNotice) {
      liveChatNoticeGuard = null;
      return;
    }
    if (nextNotice !== prevNotice) {
      liveChatNoticeGuard = createLiveChatNoticeGuard(currentLiveChatDraft(), 'any_change');
    }
  }

  function dismissStaleLiveChatNotices() {
    const draft = currentLiveChatDraft();
    if (shouldDismissLiveChatNotice(liveChatNoticeGuard, draft)) {
      clearLiveChatSnapshotNotice();
    }
    if (shouldDismissLiveChatNotice(liveChatLabelGuard, draft)) {
      clearLiveChatLabelNotice();
    }
  }

  $effect(() => {
    if (activeTab !== 'live_chat' || !hasLiveChatNoticeTarget) return;
    dismissStaleLiveChatNotices();
  });

  function applyAutoChatLabel(label: string) {
    const mode = activeLiveChatNoticeGuardMode(liveChatNoticeGuard, currentLiveChatDraft());
    jobLabel = label;
    if (mode) {
      liveChatNoticeGuard = createLiveChatNoticeGuard(currentLiveChatDraft(), mode);
    }
  }

  function armLiveChatLabelTracking(sessionId: string) {
    liveChatLabelSessionId = sessionId;
    liveChatLabelGuard = createLiveChatNoticeGuard(currentLiveChatDraft(), 'any_change');
  }

  function beginLiveChatStart() {
    clearAllLiveChatNotices();
    awaitingLiveStart = true;
    pendingLiveEvents = [];
    pendingLiveLabelEvents = [];
  }

  function buildSendLiveChatRequest(
    prompt: string,
    seedTurns: LiveChatSeedTurn[],
  ): SendLiveChatRequest {
    return {
      session_id: liveChat.sessionId,
      provider: selectedProvider,
      model: selectedModel,
      label: jobLabel,
      system: systemPrompt,
      file_paths: selectedFiles,
      think: selectedEffort,
      max_out: Number(maxOutputTokens),
      ...activeLiveChatFeatureFlags(),
      seed_turns: seedTurns,
      prompt,
      auto_name: autoName,
      name_model: nameModel,
      name_think: nameThink,
    };
  }

  function resetLiveChatOnProviderChange() {
    if (liveChat.streaming) return;
    clearAllLiveChatNotices();
    if (liveChat.sessionId) {
      liveChat = emptyLiveChatSnapshot();
      jobLabel = '';
    }
  }

  function isCodeExecutionActiveFor(provider: ProviderId, codeFlag: boolean): boolean {
    const spec = providers.find((p) => p.provider === provider);
    return Boolean(spec?.supports_code_execution && codeFlag);
  }

  async function revalidateSelectedFiles(
    provider: ProviderId,
    files: string[],
    codeFlag: boolean,
  ) {
    const seq = ++fileValidationSeq;
    const problems = await validateFiles(
      provider,
      files.map(basenameOf),
      isCodeExecutionActiveFor(provider, codeFlag),
    );
    if (seq === fileValidationSeq) {
      fileProblems = problems;
    }
  }

  function applyMaxOutputTokens(spec: ProviderSpec | null | undefined, mode: ExecutionMode) {
    const nextLimit = defaultMaxOutputTokens(spec, mode);
    if (nextLimit !== null) {
      maxOutputTokens = nextLimit;
    }
  }

  function pickDefaultModel(loadedModels: ModelItem[]): string {
    const best = loadedModels.find((m) => m.best) ?? loadedModels[0];
    return best?.name ?? '';
  }

  function applyPromptCacheDefault(spec: ProviderSpec | null | undefined, mode: ExecutionMode) {
    enablePromptCache = defaultPromptCache(spec, mode);
  }

  function applyProviderMode(spec: ProviderSpec | undefined) {
    if (spec && !spec.supported_modes.includes(selectedMode)) {
      selectedMode = 'batch';
    }
    applyMaxOutputTokens(spec, selectedMode);
    applyPromptCacheDefault(spec, selectedMode);
  }

  async function refreshProviderData(provider: ProviderId, validateCurrentFiles = true) {
    models = await listModels(provider);
    selectedModel = pickDefaultModel(models);
    selectedEffort = defaultEffortForModel(models, selectedModel);
    applyProviderMode(providers.find((p) => p.provider === provider));

    pricing = selectedModel ? await getModelPricing(provider, selectedModel) : null;
    if (validateCurrentFiles) {
      await revalidateSelectedFiles(provider, selectedFiles, enableCodeExecution);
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

  function applyLiveChatLabelEvent(event: Extract<JobEvent, { kind: 'label_chosen' }>) {
    const resolution = resolveLiveChatLabelEvent(
      event,
      liveChat.sessionId,
      liveChatLabelSessionId,
      jobLabel,
    );
    if (resolution.shouldSyncLabel) {
      applyAutoChatLabel(event.label);
    }
    if (!resolution.shouldShowNotice) return;
    const notice = buildLiveChatLabelNotice(event);
    if (notice) {
      liveChatLabelNotice = notice;
      liveChatLabelGuard = createLiveChatNoticeGuard(currentLiveChatDraft(), 'any_change');
    }
  }

  function handleLiveChatLabelChosen(event: Extract<JobEvent, { kind: 'label_chosen' }>) {
    if (awaitingLiveStart) {
      pendingLiveLabelEvents.push(event);
      return;
    }
    applyLiveChatLabelEvent(event);
  }

  function handleLabelChosenEvent(event: Extract<JobEvent, { kind: 'label_chosen' }>) {
    if (matchesSubmittedJob(event, lastSubmittedName)) {
      const notice = buildLabelChosenNotice(event);
      if (notice) {
        submitStatus = notice;
      }
      return;
    }
    handleLiveChatLabelChosen(event);
  }

  function syncSubmittedJobOnUpdate(event: Extract<JobEvent, { kind: 'updated' }>) {
    const update = resolveSubmittedJobUpdate(event, lastSubmittedName);
    if (update.shouldClearNotice) {
      clearSubmitNotice();
      return;
    }
    lastSubmittedName = update.nextSubmittedName;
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
    syncSubmittedJobOnUpdate(event);
    await (renamedSelection ? refreshJobsKeeping(event.name) : refreshJobs());
  }

  async function handleRemovedEvent(name: string) {
    jobProgress = omitKeys(jobProgress, name);
    pollErrors = omitKeys(pollErrors, name);
    lastPolledAt = omitKeys(lastPolledAt, name);
    if (lastSubmittedName === name) {
      clearSubmitNotice();
    }
    if (liveChatLabelSessionId === name) {
      clearLiveChatLabelNotice();
    }
    await refreshJobs();
  }

  type JobEventOf<K extends JobEvent['kind']> = Extract<JobEvent, { kind: K }>;
  type JobEventHandlers = {
    [K in JobEvent['kind']]: (event: JobEventOf<K>) => void | Promise<void>;
  };

  const jobEventHandlers: JobEventHandlers = {
    progress: (e) => {
      jobProgress = { ...jobProgress, [e.name]: e.step };
    },
    poll_error: (e) => {
      pollErrors = {
        ...pollErrors,
        [e.name]: { errors: e.errors, gave_up: e.gave_up, message: e.message },
      };
    },
    polled: (e) => {
      lastPolledAt = { ...lastPolledAt, [e.name]: Date.now() };
      pollErrors = omitKeys(pollErrors, e.name);
    },
    label_chosen: handleLabelChosenEvent,
    updated: handleUpdatedEvent,
    removed: (e) => handleRemovedEvent(e.name),
    finished: (e) => {
      if (desktopNotificationsEnabled) {
        void notifyJobFinished(e);
      }
    },
  };

  async function handleNotificationClick(jobName: string | null) {
    void focusMainWindow();
    if (!jobName) return;
    activeTab = 'jobs';
    await refreshJobsKeeping(jobName);
  }

  async function handleJobEvent(event: JobEvent) {
    const handler = jobEventHandlers[event.kind] as (event: JobEvent) => void | Promise<void>;
    await handler(event);
  }

  function handleLiveChatEvent(event: LiveChatEvent) {
    if (awaitingLiveStart) {
      pendingLiveEvents.push(event);
      return;
    }
    const prevNotice = liveChat.notice;
    liveChat = applyLiveChatEvent(liveChat, event);
    syncLiveChatNoticeGuard(prevNotice, liveChat.notice);
  }

  async function subscribeEvents(isDisposed: () => boolean): Promise<(() => void) | undefined> {
    const [stopJobs, stopChat, stopNotifications] = await Promise.all([
      onJobEvent((event) => void handleJobEvent(event)),
      onLiveChatEvent(handleLiveChatEvent),
      onNotificationClick((jobName) => void handleNotificationClick(jobName)),
    ]);
    const stopAll = () => {
      stopJobs();
      stopChat();
      stopNotifications();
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
    clearSubmitNotice();
    resetLiveChatOnProviderChange();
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
    applyMaxOutputTokens(currentProvider, mode);
    applyPromptCacheDefault(currentProvider, mode);
  }

  function enterLiveChatTab() {
    if (selectedMode === 'live_chat') return;
    selectedMode = 'live_chat';
    applyMaxOutputTokens(currentProvider, 'live_chat');
    applyPromptCacheDefault(currentProvider, 'live_chat');
  }

  function leaveLiveChatToNew() {
    if (selectedMode !== 'live_chat') return;
    selectedMode = currentProvider?.has_background ? lastBatchMode : 'batch';
    applyMaxOutputTokens(currentProvider, selectedMode);
    applyPromptCacheDefault(currentProvider, selectedMode);
  }

  function selectTab(tab: TabId) {
    activeTab = tab;
    if (tab === 'live_chat') enterLiveChatTab();
    if (tab === 'new') leaveLiveChatToNew();
  }

  async function onFilesChange(next: string[]) {
    selectedFiles = next;
    await revalidateSelectedFiles(selectedProvider, next, enableCodeExecution);
  }

  async function onStartJob() {
    clearSubmitNotice();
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
        cache: promptCacheApplies(currentProvider, selectedMode) && enablePromptCache,
        code: enableCodeExecution,
        auto_name: autoName,
        name_model: nameModel,
        name_think: nameThink,
      });
      lastSubmittedName = placeholder;
      selectedJobName = placeholder;
      jobLabel = '';
      searchQuery = '';
      setSubmitNotice(
        {
          kind: 'ok',
          text: 'Job gestartet. Der Status wird alle 10 Sekunden im Hintergrund geprüft – Tabwechsel unterbrechen nichts.',
        },
        'any_change',
      );
      await refreshJobs();
    } catch (err) {
      setSubmitNotice({ kind: 'err', text: String(err) }, 'any_change');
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
    prevCodeExecution = reused.code;
    selectedFiles = reused.file_paths;
    await revalidateSelectedFiles(reused.provider, reused.file_paths, reused.code);
    jobLabel = '';
    lastSubmittedName = null;
    setSubmitNotice(
      { kind: 'ok', text: reused.note },
      reused.missing_files.length > 0 ? 'files_only' : 'any_change',
    );
    activeTab = 'new';
  }

  async function applyLiveChatSeed(seed: LiveChatSeed) {
    await syncProviderAndModel(seed.provider, seed.model);
    selectedMode = 'live_chat';
    selectedEffort = seed.think || defaultEffortForModel(models, selectedModel);
    maxOutputTokens = seed.max_out;
    systemPrompt = seed.system;
    enablePromptCache = resolvePromptCache(currentProvider, 'live_chat', seed.cache);
    enableCodeExecution = Boolean(seed.code);
    prevCodeExecution = enableCodeExecution;
    jobLabel = seed.label;
    selectedFiles = seed.file_paths;
    await revalidateSelectedFiles(seed.provider, seed.file_paths, enableCodeExecution);
    liveChatDraft = '';
    clearLiveChatLabelNotice();
    liveChat = {
      sessionId: null,
      turns: turnsFromSeed(seed),
      streaming: false,
      progress: '',
      notice: null,
    };
    setLiveChatNotice({ kind: 'ok', text: seed.note }, seedNoticeDismissMode(seed));
    activeTab = 'live_chat';
  }

  async function openLiveChatJob(entry: JobEntry) {
    await syncProviderAndModel(entry.provider, entry.model);
    selectedMode = 'live_chat';
    selectedEffort = entry.think || defaultEffortForModel(models, selectedModel);
    maxOutputTokens = entry.max_out || defaultMaxOutputTokens(currentProvider, 'live_chat') || 32768;
    systemPrompt = entry.system;
    enablePromptCache = resolvePromptCache(currentProvider, 'live_chat', entry.cache);
    enableCodeExecution = Boolean(entry.code);
    prevCodeExecution = enableCodeExecution;
    jobLabel = entry.label;
    selectedFiles = entry.file_paths;
    await revalidateSelectedFiles(entry.provider, entry.file_paths, enableCodeExecution);
    clearAllLiveChatNotices();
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

  function resetLiveStartBuffers() {
    awaitingLiveStart = false;
    pendingLiveEvents = [];
    pendingLiveLabelEvents = [];
  }

  function flushPendingLiveEvents(
    pendingKey: string,
    sessionId: string,
    rowKey: string,
    trackLabelNotice: boolean,
  ) {
    const queued = pendingLiveEvents;
    const queuedLabels = pendingLiveLabelEvents;
    resetLiveStartBuffers();
    const prevNotice = liveChat.notice;
    const bound = bindStartedTurn(liveChat, pendingKey, sessionId, rowKey);
    liveChat = replayLiveChatEvents(bound, queued);
    syncLiveChatNoticeGuard(prevNotice, liveChat.notice);
    if (trackLabelNotice) {
      armLiveChatLabelTracking(sessionId);
    }
    for (const labelEv of queuedLabels) {
      applyLiveChatLabelEvent(labelEv);
    }
  }

  function activeLiveChatFeatureFlags(): { cache: boolean; code: boolean } {
    return {
      cache: promptCacheApplies(currentProvider, 'live_chat') && enablePromptCache,
      code: Boolean(currentProvider?.supports_code_execution && enableCodeExecution),
    };
  }

  async function onSendLiveChat() {
    const prompt = liveChatDraft.trim();
    if (!prompt || liveChat.streaming) return;
    const isNewSession = !liveChat.sessionId;
    const pendingKey = `pending-${liveChat.turns.length + 1}`;
    const seedTurns = seedTurnsForNextSend(liveChat);
    beginLiveChatStart();
    liveChatDraft = '';
    liveChat = startPendingTurn(liveChat, pendingKey, prompt, selectedModel);
    try {
      const started = await sendLiveChatMessage(buildSendLiveChatRequest(prompt, seedTurns));
      flushPendingLiveEvents(pendingKey, started.session_id, started.row_key, isNewSession);
      await refreshJobs();
    } catch (err) {
      resetLiveStartBuffers();
      liveChatDraft = prompt;
      liveChat = failPendingTurn(liveChat, pendingKey, String(err));
      liveChatNoticeGuard = createLiveChatNoticeGuard(currentLiveChatDraft(), 'any_change');
    }
  }

  async function onRetryLiveChat() {
    const sessionId = liveChat.sessionId;
    const lastTurn = liveChat.turns[liveChat.turns.length - 1];
    if (!sessionId || !lastTurn || liveChat.streaming) return;
    const previous = liveChat;
    beginLiveChatStart();
    liveChat = startRetryTurn(liveChat, lastTurn.key, selectedModel);
    try {
      const started = await retryLiveChatTurn({
        session_id: sessionId,
        provider: selectedProvider,
        model: selectedModel,
        system: systemPrompt,
        file_paths: selectedFiles,
        think: selectedEffort,
        max_out: Number(maxOutputTokens),
        ...activeLiveChatFeatureFlags(),
      });
      flushPendingLiveEvents(lastTurn.key, started.session_id, started.row_key, false);
      await refreshJobs();
    } catch (err) {
      resetLiveStartBuffers();
      liveChat = previous;
      setLiveChatNotice({ kind: 'err', text: String(err) });
    }
  }

  async function resolveLiveChatFileStem(sessionId: string): Promise<string> {
    const cached = storedJobs.find((j) => j.name === sessionId);
    if (cached) return cached.file_stem;
    return (await getJob(sessionId)).file_stem;
  }

  async function onExportLiveChatMarkdown() {
    const sessionId = liveChat.sessionId;
    if (!sessionId || liveChat.streaming) return;
    try {
      const stem = await resolveLiveChatFileStem(sessionId);
      const targetPath = await exportJobMarkdown(sessionId, stem);
      if (targetPath) {
        setLiveChatNotice({ kind: 'ok', text: `Markdown exportiert: ${basenameOf(targetPath)}` });
      }
    } catch (err) {
      setLiveChatNotice({ kind: 'err', text: String(err) });
    }
  }

  async function onCancelLiveChat() {
    if (!liveChat.sessionId) return;
    try {
      await cancelLiveChat(liveChat.sessionId);
    } catch (err) {
      setLiveChatNotice({ kind: 'err', text: String(err) });
    }
  }

  function onArtifactUpdated(jobName: string, rowKey: string, file: RowFile) {
    storedJobs = replaceJobRowFile(storedJobs, jobName, rowKey, file);
    if (liveChat.sessionId === jobName) {
      liveChat = replaceTurnFile(liveChat, rowKey, file);
    }
  }

  function onLiveChatArtifactUpdated(rowKey: string, file: RowFile) {
    if (liveChat.sessionId) {
      onArtifactUpdated(liveChat.sessionId, rowKey, file);
    }
  }

  function onNewLiveChat() {
    clearAllLiveChatNotices();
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
      if (liveChatLabelSessionId === name) {
        clearLiveChatLabelNotice();
      }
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
    appVersion={appInfo?.version ?? APP_VERSION}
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
          {autoName}
          {geminiKeyConfigured}
          {nameSourceChars}
          labelNotice={liveChatLabelNotice}
          bind:chatLabel={jobLabel}
          bind:systemPrompt
          bind:selectedEffort
          bind:maxOutputTokens
          bind:enablePromptCache
          bind:enableCodeExecution
          bind:draftMessage={liveChatDraft}
          {onFilesChange}
          onSend={onSendLiveChat}
          onCancel={onCancelLiveChat}
          onNewChat={onNewLiveChat}
          onRetry={onRetryLiveChat}
          onExportMarkdown={onExportLiveChatMarkdown}
          onArtifactUpdated={onLiveChatArtifactUpdated}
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
                lastCheckedAt={lastPolledAt[selectedJob.name]}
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
                {onArtifactUpdated}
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
          notificationsEnabled={desktopNotificationsEnabled}
          onNotificationsEnabledChange={(enabled) => {
            desktopNotificationsEnabled = enabled;
          }}
          {onSaveKey}
          {onDeleteKey}
          {onImportLegacy}
        />
      {/if}
    </section>
  </main>
</div>
