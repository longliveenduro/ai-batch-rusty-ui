<script lang="ts">
  import MarkdownView from './MarkdownView.svelte';
  import type { JobRow } from './api';
  import { formatDuration, formatInteger, formatSize, formatUsd } from './format';
  import { formatJobError } from './status';

  let {
    row,
    rowUsd,
    isDemo,
    actionBusy,
    onContinue,
  }: {
    row: JobRow;
    rowUsd: string | undefined;
    isDemo: boolean;
    actionBusy: boolean;
    onContinue: (rowKey: string) => void;
  } = $props();

  const errorText = $derived(formatJobError(row.error));
  const costText = $derived(formatUsd(rowUsd));
</script>

<div style="margin-top: 16px; padding-top: 12px; border-top: 1px solid var(--border);">
  <p class="muted" style="margin: 0 0 8px;">
    <strong>{row.key}</strong> · Prompt: {row.prompt}
  </p>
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
    {#if !isDemo}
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
