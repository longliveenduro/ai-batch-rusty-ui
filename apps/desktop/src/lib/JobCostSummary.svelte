<script lang="ts">
  import type { JobEntry } from './api';
  import {
    costModePhrase,
    formatInteger,
    formatUsd,
    summarizeRowTokens,
  } from './format';

  let { job }: { job: JobEntry } = $props();

  const promptCount = $derived(Object.keys(job.prompts).length);
  const tokenTotals = $derived(summarizeRowTokens(job.rows));
  const formattedTotalUsd = $derived(formatUsd(job.estimated_total_usd));
  const formattedComparisonUsd = $derived(formatUsd(job.comparison_usd));
  const hasPartialRows = $derived(
    promptCount > 0 && job.rows.length > 0 && job.rows.length < promptCount,
  );
</script>

{#if job.rows.length > 0}
  <div class="job-summary">
    {#if formattedTotalUsd}
      <div>
        {#if hasPartialRows}
          Geschätzte Kosten der bisher fertigen Prompts ({formatInteger(job.rows.length)} von
          {formatInteger(promptCount)}):
        {:else}
          Geschätzte Kosten:
        {/if}
        <strong>{formattedTotalUsd} USD</strong>
        {costModePhrase(job.mode, job.status)}.
        {#if job.comparison_label && formattedComparisonUsd}
          {job.comparison_label} wären es bei gleichen Token {formattedComparisonUsd} USD.
        {/if}
      </div>
    {:else}
      <div class="muted">
        Kosten: Für „{job.model || 'unbekannt'}“ ist kein Preis hinterlegt – sie lassen sich nicht
        schätzen.
      </div>
    {/if}
    <div class="muted" style="margin-top: 4px;">
      Eingabe-Token gesamt: {formatInteger(tokenTotals.input)}, davon aus dem Cache:
      {formatInteger(tokenTotals.cached)}{tokenTotals.cachePercent !== null ? ` (${tokenTotals.cachePercent} %)` : ''}{#if tokenTotals.tool > 0}, dazu Werkzeug-Eingabe: {formatInteger(tokenTotals.tool)}{/if}
    </div>
  </div>
{/if}
