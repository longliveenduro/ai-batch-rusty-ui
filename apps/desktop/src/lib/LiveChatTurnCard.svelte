<script lang="ts">
  import ArtifactCard from './ArtifactCard.svelte';
  import MarkdownView from './MarkdownView.svelte';
  import type { ProviderId, RowFile } from './api';
  import { copyToClipboard } from './clipboard';
  import { formatDuration, formatInteger } from './format';
  import type { LiveChatTurn } from './liveChatState';
  import { markdownToPlainText } from './plaintext';

  let {
    turn,
    sessionId = '',
    provider,
    chatStreaming = false,
    canRetry = false,
    onRetry = () => {},
    onArtifactUpdated,
  }: {
    turn: LiveChatTurn;
    sessionId?: string;
    provider?: ProviderId;
    chatStreaming?: boolean;
    canRetry?: boolean;
    onRetry?: () => void;
    onArtifactUpdated?: (file: RowFile) => void;
  } = $props();

  let copyLabel = $state('Als Text kopieren');
  let thinkingOpen = $state(false);

  const hasThinking = $derived(turn.thinking.trim().length > 0);
  const isOnlyThinking = $derived(turn.streaming && hasThinking && !turn.text);
  const isCancelled = $derived(turn.finish === 'CANCELLED');
  const isPaused = $derived(turn.finish === 'PAUSE_TURN');
  const showFooter = $derived(!turn.streaming && (turn.usage !== null || turn.secs !== null));
  const canRetryArtifacts = $derived(
    provider === 'claude' && Boolean(sessionId) && !turn.streaming && !chatStreaming,
  );

  $effect(() => {
    if (isOnlyThinking) {
      thinkingOpen = true;
    }
  });

  async function onCopyPlain() {
    const ok = await copyToClipboard(markdownToPlainText(turn.text));
    copyLabel = ok ? 'Kopiert ✓' : 'Fehler';
    setTimeout(() => {
      copyLabel = 'Als Text kopieren';
    }, 1600);
  }
</script>

<article class="chat-turn" data-turn-key={turn.key}>
  <div class="chat-bubble-user">
    <div class="chat-role">Du · {turn.key}</div>
    <div class="chat-user-text">{turn.prompt}</div>
  </div>

  <div class="chat-bubble-assistant">
    <div class="chat-assistant-head">
      <div class="row" style="gap: 8px;">
        <span class="chat-role">{turn.model || 'Assistent'}</span>
        {#if turn.streaming}
          <span class="badge accent">{isOnlyThinking ? 'Denkt …' : 'Streamt …'}</span>
        {:else if isCancelled}
          <span class="badge warn">Abgebrochen</span>
        {:else if isPaused}
          <span class="badge warn">Pausiert</span>
        {/if}
      </div>
      <div class="row-card-actions">
        {#if canRetry}
          <button type="button" class="copy-btn" onclick={onRetry}>
            Antwort neu generieren
          </button>
        {/if}
        {#if turn.text.trim() && !turn.streaming}
          <button type="button" class="copy-btn" onclick={onCopyPlain}>
            {copyLabel}
          </button>
        {/if}
      </div>
    </div>

    {#if hasThinking}
      <details class="thinking-box" bind:open={thinkingOpen}>
        <summary class="thinking-summary">
          <span class="details-title">Denkprozess</span>
          <span class="muted">{formatInteger(turn.thinking.length)} Zeichen</span>
        </summary>
        <div class="thinking-body">{turn.thinking}</div>
      </details>
    {/if}

    {#if turn.text}
      <MarkdownView markdown={turn.text} streaming={turn.streaming} />
    {:else if turn.streaming && !hasThinking}
      <p class="muted" style="margin: 0;">Warte auf Antwort …</p>
    {/if}

    {#if isCancelled}
      <div class="notice warn" style="margin-top: 8px;">
        Die Antwort wurde abgebrochen und enthält den Stand bis zum Abbruch.
      </div>
    {:else if isPaused}
      <div class="notice warn" style="margin-top: 8px;">
        Claude hat eine längere Werkzeug-Ausführung nach dem Fortsetzungslimit pausiert
        (pause_turn). Der Sandbox-Container bleibt gespeichert – schreibe z. B. „Bitte fortfahren“,
        um weiterzuarbeiten.
      </div>
    {/if}

    {#if turn.error}
      <div class="notice err" style="margin-top: 8px;">
        {turn.error}
      </div>
    {/if}

    {#if turn.files.length > 0}
      <div class="artifacts">
        {#each turn.files as file (file.id)}
          <ArtifactCard
            jobName={sessionId}
            rowKey={turn.key}
            {file}
            isDemo={false}
            canRetryDownload={canRetryArtifacts}
            onFileUpdated={onArtifactUpdated}
          />
        {/each}
      </div>
    {/if}

    {#if showFooter}
      <p class="muted chat-turn-meta">
        {#if turn.usage}
          Token: In {formatInteger(turn.usage.input)} · Cache {formatInteger(turn.usage.cached)} ·
          Denk {formatInteger(turn.usage.thinking)} · Out {formatInteger(turn.usage.output)}{turn.usage.tool > 0 ? ` · Tool ${formatInteger(turn.usage.tool)}` : ''}
        {/if}
        {#if turn.secs !== null}
          {turn.usage ? ' · ' : ''}Dauer {formatDuration(turn.secs)}
        {/if}
      </p>
    {/if}
  </div>
</article>
