<script lang="ts">
  import FilePicker from './FilePicker.svelte';
  import LiveChatTurnCard from './LiveChatTurnCard.svelte';
  import type { KeyStatus, ModelItem, ProviderId, ProviderSpec } from './api';
  import {
    canSendLiveChat,
    isLiveChatSubmitShortcut,
    type LiveChatSnapshot,
  } from './liveChatState';

  let {
    selectedProvider,
    currentProvider,
    currentModel,
    currentKeyStatus,
    selectedFiles,
    fileProblems,
    effortsAsOf,
    snapshot,
    chatLabel = $bindable(),
    systemPrompt = $bindable(),
    selectedEffort = $bindable(),
    maxOutputTokens = $bindable(),
    draftMessage = $bindable(),
    onFilesChange,
    onSend,
    onCancel,
    onNewChat,
  }: {
    selectedProvider: ProviderId;
    currentProvider: ProviderSpec | null;
    currentModel: ModelItem | null;
    currentKeyStatus: KeyStatus | null;
    selectedFiles: string[];
    fileProblems: string[];
    effortsAsOf: string;
    snapshot: LiveChatSnapshot;
    chatLabel: string;
    systemPrompt: string;
    selectedEffort: string;
    maxOutputTokens: number;
    draftMessage: string;
    onFilesChange: (next: string[]) => void;
    onSend: () => void;
    onCancel: () => void;
    onNewChat: () => void;
  } = $props();

  let optionsOpen = $state(false);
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
</script>

<div class="card live-chat-card">
  <div class="live-chat-header">
    <div class="row" style="gap: 10px;">
      <h2>Live-Chat ({providerName})</h2>
      {#if snapshot.sessionId}
        <span class="badge ok">Gespeichert</span>
      {:else if snapshot.turns.length > 0}
        <span class="badge accent">Vorbereitet (wird beim Senden gespeichert)</span>
      {:else}
        <span class="badge">Neu</span>
      {/if}
    </div>
    <div class="row" style="gap: 8px;">
      <span class="muted">Standardpreis · SSE-Streaming</span>
      <button type="button" class="btn btn-compact" disabled={snapshot.streaming} onclick={onNewChat}>
        Neuer Chat
      </button>
    </div>
  </div>

  <details class="composer-system" bind:open={optionsOpen}>
    <summary class="composer-system-summary">
      <span class="details-title">Dateien, Systemanweisung & Optionen</span>
      <span class="muted">
        {selectedFiles.length > 0 ? `${selectedFiles.length} Datei(en) · ` : ''}Denktiefe:
        {selectedEffort}
      </span>
    </summary>
    <div class="live-chat-options-body">
      <FilePicker
        files={selectedFiles}
        problems={fileProblems}
        providerName={providerName}
        filesHint={currentProvider?.files_hint ?? ''}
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
            placeholder="z. B. Architektur-Rückfragen"
            bind:value={chatLabel}
          />
        </div>
      </div>
    </div>
  </details>

  <div class="chat-messages" bind:this={messagesEl}>
    {#if snapshot.turns.length === 0}
      <p class="muted chat-empty">
        Stelle eine Frage für eine direkte Streaming-Antwort über {providerName}. Alle Runden und
        der Denkprozess werden automatisch in SQLite gespeichert und erscheinen auch im Tab
        „Jobs & Ergebnisse“.
      </p>
    {:else}
      {#each snapshot.turns as turn (turn.key)}
        <LiveChatTurnCard {turn} />
      {/each}
    {/if}
  </div>

  {#if snapshot.progress}
    <div class="notice warn">{snapshot.progress}</div>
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
