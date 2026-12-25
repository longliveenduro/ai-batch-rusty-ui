<script lang="ts">
  import FilePicker from './FilePicker.svelte';
  import NewJobOptions from './NewJobOptions.svelte';
  import {
    activeFilesHint,
    type ExecutionMode,
    type KeyStatus,
    type ModelItem,
    type ProviderId,
    type ProviderSpec,
  } from './api';
  import { unreadyProviderHint, type StatusMessage } from './jobState';
  import { formatDefaultLabel } from './naming';
  import { TALK_NEW, splitPrompts, unfinishedConversations } from './talk';

  let {
    selectedProvider,
    currentProvider,
    currentModel,
    currentKeyStatus,
    selectedMode,
    selectedFiles,
    fileProblems,
    effortsAsOf,
    autoName,
    geminiKeyConfigured,
    nameSourceChars,
    starting,
    lastSubmittedProgress,
    submitStatus,
    jobLabel = $bindable(),
    systemPrompt = $bindable(),
    promptsText = $bindable(),
    selectedEffort = $bindable(),
    maxOutputTokens = $bindable(),
    enablePromptCache = $bindable(),
    enableCodeExecution = $bindable(),
    onFilesChange,
    onStartJob,
  }: {
    selectedProvider: ProviderId;
    currentProvider: ProviderSpec | null;
    currentModel: ModelItem | null;
    currentKeyStatus: KeyStatus | null;
    selectedMode: ExecutionMode;
    selectedFiles: string[];
    fileProblems: string[];
    effortsAsOf: string;
    autoName: boolean;
    geminiKeyConfigured: boolean;
    nameSourceChars: number;
    starting: boolean;
    lastSubmittedProgress: string | undefined;
    submitStatus: StatusMessage | null;
    jobLabel: string;
    systemPrompt: string;
    promptsText: string;
    selectedEffort: string;
    maxOutputTokens: number;
    enablePromptCache: boolean;
    enableCodeExecution: boolean;
    onFilesChange: (next: string[]) => void;
    onStartJob: () => void;
  } = $props();

  let systemExpanded = $state(false);
  let prevHasSystem = false;

  const hasSystemPrompt = $derived(systemPrompt.trim().length > 0);

  $effect(() => {
    const hasSystem = systemPrompt.trim().length > 0;
    if (hasSystem && !prevHasSystem) {
      systemExpanded = true;
    }
    prevHasSystem = hasSystem;
  });

  const providerDisplayName = $derived(currentProvider?.display_name ?? selectedProvider);
  const namingActive = $derived(autoName && geminiKeyConfigured);
  const prompts = $derived(splitPrompts(promptsText));
  const promptCount = $derived(prompts.length);
  const unfinishedPromptNumbers = $derived(unfinishedConversations(prompts));
  const hasUnfinishedConversation = $derived(unfinishedPromptNumbers.length > 0);
  const unreadyHint = $derived(unreadyProviderHint(currentProvider));
  const showMissingKeyHint = $derived(Boolean(currentProvider && !currentKeyStatus?.configured));
  const providerReadyAndConfigured = $derived(
    Boolean(currentProvider?.batch_ready) && Boolean(currentKeyStatus?.configured),
  );
  const canStart = $derived(
    providerReadyAndConfigured &&
      fileProblems.length === 0 &&
      promptCount > 0 &&
      !hasUnfinishedConversation &&
      !starting,
  );
  const showMissingPromptHint = $derived(
    providerReadyAndConfigured && fileProblems.length === 0 && promptCount === 0 && !starting,
  );
  const defaultLabelPlaceholder = $derived(
    formatDefaultLabel(selectedProvider, selectedMode, Boolean(currentProvider?.has_background)),
  );
  const nameFieldPlaceholder = $derived(
    namingActive ? 'automatisch aus dem Prompt' : defaultLabelPlaceholder,
  );
  const startButtonLabel = $derived(
    starting
      ? 'Startet …'
      : selectedMode === 'background'
        ? 'Im Hintergrund starten'
        : 'Batch starten',
  );
  const showCrossProviderHint = $derived(
    namingActive && selectedProvider !== 'gemini' && !jobLabel.trim(),
  );
  const hasNotices = $derived(Boolean(unreadyHint) || showMissingKeyHint || Boolean(submitStatus));
</script>

<div class="card new-request-card">
  <div class="composer-header">
    <h2>Neue Anfrage ({providerDisplayName})</h2>
    <div class="composer-header-meta">
      {#if currentProvider?.batch_window}
        <span class="muted">{currentProvider.batch_window}</span>
      {/if}
      <span
        class="prefix-pill"
        title="Stabile Prefix-Reihenfolge für optimales Prompt-Caching: [Systemanweisung] → [Dateien] → [Prompt]"
      >
        Prefix: System → Dateien → Prompt
      </span>
    </div>
  </div>

  <FilePicker
    files={selectedFiles}
    problems={fileProblems}
    providerName={providerDisplayName}
    filesHint={activeFilesHint(currentProvider, enableCodeExecution)}
    onChange={onFilesChange}
  />

  <details class="composer-system" bind:open={systemExpanded}>
    <summary class="composer-system-summary">
      <span class="details-title">Systemanweisung (optional)</span>
      {#if hasSystemPrompt}
        <span class="badge accent">Aktiv</span>
      {:else}
        <span class="muted">Optional · bei Bedarf aufklappen</span>
      {/if}
    </summary>
    <div class="composer-system-body">
      <label for="system-input" class="sr-only">Systemanweisung (optional)</label>
      <textarea
        id="system-input"
        rows="3"
        placeholder="Optional, z. B. Antworte präzise auf Deutsch mit klaren Überschriften."
        bind:value={systemPrompt}
      ></textarea>
    </div>
  </details>

  <div class="field prompt-field">
    <div class="prompt-header">
      <label for="prompts-input" class="prompt-label">Prompts</label>
      <div class="prompt-header-meta">
        <span class="muted">Trenner: <code>---</code> auf eigener Zeile</span>
        <span class={['badge', { ok: promptCount > 0 }]}>{promptCount} erkannt</span>
      </div>
    </div>
    <textarea
      id="prompts-input"
      rows="6"
      placeholder="Prompt eingeben … (mehrere Prompts mit --- auf eigener Zeile trennen)"
      bind:value={promptsText}
    ></textarea>
  </div>

  {#if hasUnfinishedConversation}
    <div class="notice warn">
      {`Unter „${TALK_NEW}“ fehlt noch dein neuer Prompt (Prompt ${unfinishedPromptNumbers.join(', ')}). Der Start ist erst möglich, wenn dort Text steht.`}
    </div>
  {/if}

  <NewJobOptions
    {currentProvider}
    {currentModel}
    {selectedMode}
    {selectedFiles}
    {effortsAsOf}
    {providerDisplayName}
    {nameFieldPlaceholder}
    {nameSourceChars}
    {showCrossProviderHint}
    bind:selectedEffort
    bind:maxOutputTokens
    bind:jobLabel
    bind:enablePromptCache
    bind:enableCodeExecution
  />

  <div class="composer-footer">
    <div class="composer-footer-hint">
      {#if lastSubmittedProgress}
        <span class="muted">{lastSubmittedProgress}</span>
      {:else if showMissingPromptHint}
        <span class="muted">Trage mindestens einen Prompt ein, um zu starten.</span>
      {/if}
    </div>
    <button type="button" class="btn primary btn-lg" disabled={!canStart} onclick={onStartJob}>
      {startButtonLabel}
    </button>
  </div>

  {#if hasNotices}
    <div class="composer-notices">
      {#if unreadyHint}
        <div class="notice warn">{unreadyHint}</div>
      {:else if showMissingKeyHint && currentProvider}
        <div class="notice warn">
          Für {currentProvider.display_name} ist kein API-Key hinterlegt. Trage ihn im Tab
          „Import & Einstellungen“ ein oder setze <code>{currentProvider.env_var_name}</code>.
        </div>
      {/if}

      {#if submitStatus}
        <div class={['notice', submitStatus.kind]}>
          {submitStatus.text}
        </div>
      {/if}
    </div>
  {/if}
</div>
