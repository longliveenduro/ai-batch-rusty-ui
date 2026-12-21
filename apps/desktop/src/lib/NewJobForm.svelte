<script lang="ts">
  import FilePicker from './FilePicker.svelte';
  import type { ExecutionMode, KeyStatus, ModelItem, ProviderId, ProviderSpec } from './api';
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

  const providerDisplayName = $derived(currentProvider?.display_name ?? selectedProvider);
  const namingActive = $derived(autoName && geminiKeyConfigured);
  const hasCustomEffort = $derived(
    selectedEffort !== 'Standard' && !(currentModel?.efforts ?? []).includes(selectedEffort),
  );
  const prompts = $derived(splitPrompts(promptsText));
  const promptCount = $derived(prompts.length);
  const unfinishedPromptNumbers = $derived(unfinishedConversations(prompts));
  const hasUnfinishedConversation = $derived(unfinishedPromptNumbers.length > 0);
  const unreadyHint = $derived(unreadyProviderHint(currentProvider));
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
  const maxOutputLimit = $derived(
    selectedMode === 'background'
      ? currentProvider?.max_output_tokens_background
      : currentProvider?.max_output_tokens_batch,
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
</script>

<div class="card new-request-card">
  <h2>Neue Anfrage ({providerDisplayName})</h2>
  <p class="muted" style="margin: 0;">
    Stabile Prefix-Reihenfolge: <code>[Systemanweisung] → [Dateien] → [Prompt]</code>.
    {currentProvider?.batch_window ?? ''}
  </p>

  <FilePicker
    files={selectedFiles}
    problems={fileProblems}
    providerName={providerDisplayName}
    filesHint={currentProvider?.files_hint ?? ''}
    onChange={onFilesChange}
  />

  <div class="field" style="margin-top: 14px;">
    <label for="system-input">Systemanweisung (optional)</label>
    <textarea
      id="system-input"
      rows="2"
      placeholder="Optional, z. B. Antworte präzise auf Deutsch mit klaren Überschriften."
      bind:value={systemPrompt}
    ></textarea>
  </div>

  <div class="field prompt-field" style="margin-top: 14px;">
    <label for="prompts-input">
      Prompts (mehrere mit <code>---</code> auf eigener Zeile trennen · {promptCount} erkannt)
    </label>
    <textarea
      id="prompts-input"
      rows="5"
      placeholder="Prompt eingeben … (mehrere Prompts mit --- auf eigener Zeile trennen)"
      bind:value={promptsText}
    ></textarea>
  </div>

  {#if hasUnfinishedConversation}
    <div class="notice warn" style="margin-top: 10px;">
      {`Unter „${TALK_NEW}“ fehlt noch dein neuer Prompt (Prompt ${unfinishedPromptNumbers.join(', ')}). Der Start ist erst möglich, wenn dort Text steht.`}
    </div>
  {/if}

  <div class="grid-2" style="margin-top: 14px;">
    <div class="field">
      <label for="effort-select">Denktiefe (Stand {effortsAsOf})</label>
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
        Max. Ausgabe-Token (Limit: {maxOutputLimit})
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
    {#if showCrossProviderHint}
      <p class="muted" style="margin: 0;">
        Der Name wird mit Gemini erzeugt: Ein Auszug der Prompts (höchstens {nameSourceChars}
        Zeichen, ohne Dateien) geht dafür an Google, auch bei einem
        {providerDisplayName}-Lauf. Abschalten: Seitenleiste, „Namen der Einträge“.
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
      {startButtonLabel}
    </button>
    {#if lastSubmittedProgress}
      <span class="muted">{lastSubmittedProgress}</span>
    {:else if showMissingPromptHint}
      <span class="muted">Trage mindestens einen Prompt ein, um zu starten.</span>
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
