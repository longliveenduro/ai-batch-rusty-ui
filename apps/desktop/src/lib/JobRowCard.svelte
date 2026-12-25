<script lang="ts">
  import ArtifactCard from './ArtifactCard.svelte';
  import MarkdownView from './MarkdownView.svelte';
  import VerbatimTextBox from './VerbatimTextBox.svelte';
  import type { JobRow, ProviderId, RowFile } from './api';
  import { copyToClipboard } from './clipboard';
  import { formatDuration, formatInteger, formatRawUsage, formatUsd } from './format';
  import { markdownToPlainText } from './plaintext';
  import { formatJobError } from './status';
  import { conversationText, parseConversation, rowHistoryTurns, shortPrompt } from './talk';

  let {
    jobName = '',
    provider,
    canRetryArtifacts,
    row,
    fallbackPrompt = '',
    rowUsd,
    isDemo,
    actionBusy,
    onContinue,
    onStartLiveChat = () => {},
    onArtifactUpdated,
  }: {
    jobName?: string;
    provider?: ProviderId;
    canRetryArtifacts?: boolean;
    row: JobRow;
    fallbackPrompt?: string;
    rowUsd: string | undefined;
    isDemo: boolean;
    actionBusy: boolean;
    onContinue: (rowKey: string) => void;
    onStartLiveChat?: (rowKey: string) => void;
    onArtifactUpdated?: (file: RowFile) => void;
  } = $props();

  let copyLabel = $state('Als Text kopieren');
  let showPrompt = $state(false);
  let showHistory = $state(false);
  let showRawUsage = $state(false);
  let lastIdentity: string | null = null;

  $effect(() => {
    const identity = `${jobName}\0${row.key}`;
    if (identity !== lastIdentity) {
      lastIdentity = identity;
      showPrompt = false;
      showHistory = false;
      showRawUsage = false;
    }
  });

  const errorText = $derived(formatJobError(row.error));
  const costText = $derived(formatUsd(rowUsd));
  const effectivePrompt = $derived(row.prompt || fallbackPrompt);
  const promptPreview = $derived(shortPrompt(effectivePrompt));
  const promptTurnsCount = $derived(showPrompt ? parseConversation(effectivePrompt).turns.length : 0);
  const historyTurns = $derived(rowHistoryTurns(row.prompt, row.text, fallbackPrompt));
  const historyText = $derived(showHistory && historyTurns ? conversationText(historyTurns) : '');
  const rawUsageJson = $derived(formatRawUsage(row.usage.raw));
  const hasThinking = $derived(Boolean(row.thinking && row.thinking.trim()));
  const allowArtifactRetry = $derived(
    (canRetryArtifacts ?? provider === 'claude') && !isDemo && !actionBusy && Boolean(jobName),
  );

  async function onCopyPlainText() {
    const plain = markdownToPlainText(row.text);
    const ok = await copyToClipboard(plain);
    copyLabel = ok ? 'Kopiert ✓' : 'Fehler';
    setTimeout(() => {
      copyLabel = 'Als Text kopieren';
    }, 1600);
  }
</script>

<div style="margin-top: 16px; padding-top: 12px; border-top: 1px solid var(--border);">
  <div class="row row-card-header">
    <p class="muted" style="margin: 0;">
      <strong>{row.key}</strong> · Prompt: {promptPreview}
    </p>
    <div class="row-card-actions">
      {#if effectivePrompt}
        <button
          type="button"
          class={['copy-btn', { active: showPrompt }]}
          aria-expanded={showPrompt}
          onclick={() => (showPrompt = !showPrompt)}
        >
          Prompt im Wortlaut
        </button>
      {/if}
      {#if row.text.trim()}
        <button type="button" class="copy-btn" onclick={onCopyPlainText}>
          {copyLabel}
        </button>
      {/if}
    </div>
  </div>
  {#if showPrompt && effectivePrompt}
    <div class="row-detail-panel">
      {#if promptTurnsCount > 0}
        <p class="muted" style="margin: 0 0 6px;">
          Setzt ein früheres Gespräch fort: Der Prompt enthält den Verlauf von
          {formatInteger(promptTurnsCount)} Runde(n) vor dem neuen Prompt.
        </p>
      {/if}
      <VerbatimTextBox
        text={effectivePrompt}
        label={`Prompt (${row.key})`}
        copyAriaLabel={`Prompt ${row.key} kopieren`}
      />
    </div>
  {/if}
  {#if hasThinking}
    <details class="thinking-box" style="margin-bottom: 10px;">
      <summary class="thinking-summary">
        <span class="details-title">Denkprozess</span>
        <span class="muted">{formatInteger(row.thinking!.length)} Zeichen</span>
      </summary>
      <div class="thinking-body">{row.thinking}</div>
    </details>
  {/if}
  {#if row.text}
    <MarkdownView markdown={row.text} />
  {/if}
  {#if errorText}
    <div class="notice err" style="margin-top: 8px;">
      {errorText}
    </div>
  {:else if !row.text && row.files.length === 0}
    <p class="muted">(Kein Textinhalt in dieser Zeile)</p>
  {/if}
  {#if row.files.length > 0}
    <div class="artifacts">
      {#each row.files as file (file.id)}
        <ArtifactCard
          {jobName}
          rowKey={row.key}
          {file}
          {isDemo}
          canRetryDownload={allowArtifactRetry}
          onFileUpdated={onArtifactUpdated}
        />
      {/each}
    </div>
  {/if}
  {#if row.finish_notice}
    <div class="notice warn" style="margin-top: 10px;">
      <div>{row.finish_notice.warning}</div>
      {#if row.finish_notice.hint}
        <p class="muted" style="margin: 6px 0 0;">{row.finish_notice.hint}</p>
      {/if}
    </div>
  {/if}
  <div class="row" style="justify-content: space-between; margin-top: 10px;">
    <p class="muted" style="margin: 0;">
      Token: In {formatInteger(row.usage.input)} · Cache {formatInteger(row.usage.cached)} · Denk
      {formatInteger(row.usage.thinking)} · Out {formatInteger(row.usage.output)} · Tool
      {formatInteger(row.usage.tool)}{costText ? ` · ca. ${costText} USD` : ''}{row.secs !== null ? ` · Dauer ${formatDuration(row.secs)}` : ''}
    </p>
    <div class="row-card-actions">
      {#if historyTurns}
        <button
          type="button"
          class={['btn', 'btn-compact', { active: showHistory }]}
          aria-expanded={showHistory}
          onclick={() => (showHistory = !showHistory)}
        >
          Verlaufstext zeigen
        </button>
      {/if}
      {#if !isDemo}
        <button
          type="button"
          class="btn"
          title="Aus Batch-Antwort Live-Chat starten"
          disabled={actionBusy || !row.text.trim()}
          onclick={() => onStartLiveChat(row.key)}
        >
          Live-Chat starten
        </button>
        <button
          type="button"
          class="btn"
          disabled={actionBusy || !row.text.trim()}
          onclick={() => onContinue(row.key)}
        >
          Gespräch fortsetzen
        </button>
      {/if}
    </div>
  </div>
  {#if showHistory && historyTurns}
    <div class="row-detail-panel">
      <p class="muted" style="margin: 0 0 6px;">
        Verlauf aus {formatInteger(historyTurns.length)} Runde(n),
        {formatInteger(historyText.length)} Zeichen.
      </p>
      <VerbatimTextBox
        text={historyText}
        label="Verlaufstext"
        copyAriaLabel="Verlaufstext kopieren"
      />
    </div>
  {/if}
  {#if rawUsageJson}
    <details class="row-raw-usage" bind:open={showRawUsage}>
      <summary class="row-raw-usage-summary">
        <span class="details-title">Roh-Usage (JSON)</span>
      </summary>
      {#if showRawUsage}
        <div class="row-raw-usage-body">
          <VerbatimTextBox
            text={rawUsageJson}
            label="usage.raw"
            copyAriaLabel={`Roh-Usage von ${row.key} kopieren`}
          />
        </div>
      {/if}
    </details>
  {/if}
</div>
