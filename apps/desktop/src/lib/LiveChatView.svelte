<script lang="ts">
  import FeatureToggles from './FeatureToggles.svelte';
  import FilePicker from './FilePicker.svelte';
  import LiveChatTurnCard from './LiveChatTurnCard.svelte';
  import {
    activeFilesHint,
    type KeyStatus,
    type ModelItem,
    type ProviderId,
    type ProviderSpec,
    type RowFile,
  } from './api';
  import { copyToClipboard } from './clipboard';
  import type { StatusMessage } from './jobState';
  import {
    evaluateLongChatWarning,
    formatLiveChatOptionsSummary,
    formatLiveChatTranscript,
    formatLongChatStats,
    needsNewChatConfirmation,
    newChatConfirmMessage,
  } from './liveChatFormat';
  import {
    canRetryTurn,
    canSendLiveChat,
    isLiveChatSubmitShortcut,
    type LiveChatSnapshot,
  } from './liveChatState';
  import { formatDefaultLabel } from './naming';
  import { promptCacheApplies } from './promptCache';

  let {
    selectedProvider,
    currentProvider,
    currentModel,
    currentKeyStatus,
    selectedFiles,
    fileProblems,
    effortsAsOf,
    snapshot,
    autoName = false,
    geminiKeyConfigured = false,
    nameSourceChars = 1500,
    labelNotice = null,
    chatLabel = $bindable(),
    systemPrompt = $bindable(),
    selectedEffort = $bindable(),
    maxOutputTokens = $bindable(),
    enablePromptCache = $bindable(false),
    enableCodeExecution = $bindable(false),
    draftMessage = $bindable(),
    onFilesChange,
    onSend,
    onCancel,
    onNewChat,
    onRetry = () => {},
    onExportMarkdown = () => {},
    onArtifactUpdated,
  }: {
    selectedProvider: ProviderId;
    currentProvider: ProviderSpec | null;
    currentModel: ModelItem | null;
    currentKeyStatus: KeyStatus | null;
    selectedFiles: string[];
    fileProblems: string[];
    effortsAsOf: string;
    snapshot: LiveChatSnapshot;
    autoName?: boolean;
    geminiKeyConfigured?: boolean;
    nameSourceChars?: number;
    labelNotice?: StatusMessage | null;
    chatLabel: string;
    systemPrompt: string;
    selectedEffort: string;
    maxOutputTokens: number;
    enablePromptCache?: boolean;
    enableCodeExecution?: boolean;
    draftMessage: string;
    onFilesChange: (next: string[]) => void;
    onSend: () => void;
    onCancel: () => void;
    onNewChat: () => void;
    onRetry?: () => void;
    onExportMarkdown?: () => void;
    onArtifactUpdated?: (rowKey: string, file: RowFile) => void;
  } = $props();

  let optionsOpen = $state(false);
  let confirmingNewChat = $state(false);
  let copyTranscriptLabel = $state('Gesamten Verlauf kopieren');
  let longChatWarningDismissed = $state(false);
  let lastWarningScope = '';
  let messagesEl: HTMLDivElement | null = $state(null);

  const providerName = $derived(currentProvider?.display_name ?? selectedProvider);
  const ready = $derived(Boolean(currentProvider?.live_chat_ready));
  const keyConfigured = $derived(Boolean(currentKeyStatus?.configured));
  const showMissingKey = $derived(Boolean(currentProvider && !keyConfigured));
  const maxOutputLimit = $derived(currentProvider?.max_output_tokens_batch ?? 32768);
  const hasCustomEffort = $derived(
    selectedEffort !== 'Standard' && !(currentModel?.efforts ?? []).includes(selectedEffort),
  );
  const sendEnabled = $derived(
    canSendLiveChat(ready, keyConfigured, fileProblems.length, draftMessage, snapshot.streaming),
  );
  const hasTurns = $derived(snapshot.turns.length > 0);
  const canExport = $derived(Boolean(snapshot.sessionId) && hasTurns && !snapshot.streaming);
  const needsNewConfirm = $derived(needsNewChatConfirmation(snapshot, draftMessage));
  const confirmNewText = $derived(newChatConfirmMessage(snapshot, draftMessage));
  const namingActive = $derived(!snapshot.sessionId && autoName && geminiKeyConfigured);
  const labelPlaceholder = $derived(
    namingActive
      ? 'automatisch aus dem Prompt'
      : formatDefaultLabel(selectedProvider, 'live_chat', false),
  );
  const showCrossProviderHint = $derived(
    namingActive && selectedProvider !== 'gemini' && !chatLabel.trim(),
  );
  const longChatWarning = $derived(evaluateLongChatWarning(snapshot.turns));
  const cacheActive = $derived(
    promptCacheApplies(currentProvider, 'live_chat') && enablePromptCache,
  );
  const cacheSummaryLabel = $derived(
    cacheActive ? (currentProvider?.prompt_cache_short_label ?? 'Cache') : null,
  );
  const optionsSummary = $derived(
    formatLiveChatOptionsSummary(
      selectedFiles.length,
      selectedEffort,
      cacheSummaryLabel,
      Boolean(currentProvider?.supports_code_execution && enableCodeExecution),
    ),
  );

  $effect(() => {
    const scope = snapshot.turns.length === 0 ? '' : (snapshot.sessionId ?? '__seed__');
    if (scope !== lastWarningScope) {
      lastWarningScope = scope;
      longChatWarningDismissed = false;
    }
  });

  $effect(() => {
    if (!needsNewConfirm || snapshot.streaming) {
      confirmingNewChat = false;
    }
  });

  $effect(() => {
    const last = snapshot.turns[snapshot.turns.length - 1];
    if (!messagesEl || !last) return;
    void last.text.length;
    void last.thinking.length;
    messagesEl.scrollTop = messagesEl.scrollHeight;
  });

  function onComposerKeydown(event: KeyboardEvent) {
    if (sendEnabled && isLiveChatSubmitShortcut(event)) {
      event.preventDefault();
      onSend();
    }
  }

  async function onCopyTranscript() {
    const ok = await copyToClipboard(formatLiveChatTranscript(snapshot.turns, chatLabel));
    copyTranscriptLabel = ok ? 'Kopiert ✓' : 'Fehler';
    setTimeout(() => {
      copyTranscriptLabel = 'Gesamten Verlauf kopieren';
    }, 1600);
  }

  function onNewChatClick() {
    if (needsNewConfirm) {
      confirmingNewChat = true;
      return;
    }
    onNewChat();
  }

  function onConfirmNewChat() {
    confirmingNewChat = false;
    onNewChat();
  }
</script>

<div class="card live-chat-card">
  <div class="live-chat-header">
    <div class="row" style="gap: 10px;">
      <h2>Live-Chat ({providerName})</h2>
      {#if chatLabel.trim()}
        <span class="live-chat-title" title={chatLabel.trim()}>{chatLabel.trim()}</span>
      {/if}
      {#if snapshot.sessionId}
        <span class="badge ok">Gespeichert</span>
      {:else if hasTurns}
        <span class="badge accent">Vorbereitet (wird beim Senden gespeichert)</span>
      {:else}
        <span class="badge">Neu</span>
      {/if}
    </div>
    <div class="row" style="gap: 8px;">
      <span class="muted">Standardpreis · SSE-Streaming</span>
      {#if hasTurns}
        <button
          type="button"
          class="btn btn-compact"
          disabled={snapshot.streaming}
          onclick={onCopyTranscript}
        >
          {copyTranscriptLabel}
        </button>
      {/if}
      {#if snapshot.sessionId && hasTurns}
        <button
          type="button"
          class="btn btn-compact"
          disabled={!canExport}
          onclick={onExportMarkdown}
        >
          Als Markdown exportieren
        </button>
      {/if}
      {#if confirmingNewChat}
        <span class="muted">{confirmNewText}</span>
        <button
          type="button"
          class="btn danger btn-compact"
          disabled={snapshot.streaming}
          onclick={onConfirmNewChat}
        >
          Verwerfen & neu
        </button>
        <button
          type="button"
          class="btn btn-compact"
          onclick={() => (confirmingNewChat = false)}
        >
          Abbrechen
        </button>
      {:else}
        <button
          type="button"
          class="btn btn-compact"
          disabled={snapshot.streaming}
          onclick={onNewChatClick}
        >
          Neuer Chat
        </button>
      {/if}
    </div>
  </div>

  <details class="composer-system" bind:open={optionsOpen}>
    <summary class="composer-system-summary">
      <span class="details-title">Dateien, Systemanweisung & Optionen</span>
      <span class="muted">{optionsSummary}</span>
    </summary>
    <div class="live-chat-options-body">
      <FilePicker
        files={selectedFiles}
        problems={fileProblems}
        providerName={providerName}
        filesHint={activeFilesHint(currentProvider, enableCodeExecution)}
        onChange={onFilesChange}
      />
      <div class="field">
        <label for="chat-system-input">Systemanweisung (optional)</label>
        <textarea
          id="chat-system-input"
          rows="2"
          placeholder="Optional, z. B. Antworte präzise auf Deutsch."
          bind:value={systemPrompt}
        ></textarea>
      </div>
      <div class="grid-3">
        <div class="field">
          <label for="chat-effort-select">Denktiefe (Stand {effortsAsOf})</label>
          <select id="chat-effort-select" bind:value={selectedEffort}>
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
          <label for="chat-max-out-input">Max. Ausgabe-Token (Limit: {maxOutputLimit})</label>
          <input
            id="chat-max-out-input"
            type="number"
            min="256"
            step="256"
            bind:value={maxOutputTokens}
          />
        </div>
        <div class="field">
          <label for="chat-label-input">Chat-Name (optional)</label>
          <input
            id="chat-label-input"
            type="text"
            placeholder={labelPlaceholder}
            bind:value={chatLabel}
          />
        </div>
      </div>
      {#if showCrossProviderHint}
        <p class="muted options-hint">
          Der Chat-Name wird mit Gemini erzeugt: Ein Auszug des ersten Prompts (höchstens
          {nameSourceChars} Zeichen, ohne Dateien) geht dafür an Google, auch bei einem
          {providerName}-Chat. Abschalten: Seitenleiste, „Namen der Einträge“.
        </p>
      {/if}
      <FeatureToggles
        {currentProvider}
        selectedMode="live_chat"
        {selectedFiles}
        bind:enablePromptCache
        bind:enableCodeExecution
      />
    </div>
  </details>

  {#if longChatWarning && !longChatWarningDismissed}
    <div class="notice warn live-chat-long-warning">
      <span>
        <strong>Langer Verlauf ({formatLongChatStats(longChatWarning)}):</strong>
        Bei jeder weiteren Nachricht wird der gesamte bisherige Textverlauf erneut zum
        Standardpreis gesendet ({selectedProvider === 'gemini'
          ? 'inklusive der Denk-Signaturen früherer Antworten, die Google als Eingabe-Token berechnet'
          : 'frühere Denkprozesse werden nicht erneut übertragen'}). Bei einem Themenwechsel spart
        „Neuer Chat“ Token.
      </span>
      <button
        type="button"
        class="btn btn-compact"
        onclick={() => (longChatWarningDismissed = true)}
      >
        Ausblenden
      </button>
    </div>
  {/if}

  <div class="chat-messages" bind:this={messagesEl}>
    {#if !hasTurns}
      <p class="muted chat-empty">
        Stelle eine Frage für eine direkte Streaming-Antwort über {providerName}. Alle Runden und
        der Denkprozess werden automatisch in SQLite gespeichert und erscheinen auch im Tab
        „Jobs & Ergebnisse“.
      </p>
    {:else}
      {#each snapshot.turns as turn, index (turn.key)}
        <LiveChatTurnCard
          {turn}
          sessionId={snapshot.sessionId ?? ''}
          provider={selectedProvider}
          chatStreaming={snapshot.streaming}
          canRetry={canRetryTurn(snapshot, index)}
          {onRetry}
          onArtifactUpdated={(file) => onArtifactUpdated?.(turn.key, file)}
        />
      {/each}
    {/if}
  </div>

  {#if snapshot.progress}
    <div class="notice warn">{snapshot.progress}</div>
  {/if}
  {#if labelNotice}
    <div class={['notice', labelNotice.kind]}>{labelNotice.text}</div>
  {/if}
  {#if snapshot.notice}
    <div class={['notice', snapshot.notice.kind]}>{snapshot.notice.text}</div>
  {/if}
  {#if showMissingKey && currentProvider}
    <div class="notice warn">
      Für {currentProvider.display_name} ist kein API-Key hinterlegt. Trage ihn im Tab „Import &
      Einstellungen“ ein oder setze <code>{currentProvider.env_var_name}</code>.
    </div>
  {/if}

  <div class="chat-composer">
    <textarea
      id="chat-draft-input"
      rows="3"
      placeholder="Nachricht schreiben … (Strg+Enter zum Senden)"
      bind:value={draftMessage}
      onkeydown={onComposerKeydown}
      disabled={snapshot.streaming}
    ></textarea>
    <div class="chat-composer-actions">
      {#if snapshot.streaming}
        <button type="button" class="btn danger btn-lg" onclick={onCancel}>
          Abbrechen
        </button>
      {:else}
        <button type="button" class="btn primary btn-lg" disabled={!sendEnabled} onclick={onSend}>
          Senden
        </button>
      {/if}
    </div>
  </div>
</div>
