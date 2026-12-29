<script lang="ts">
  import type { JobEntry } from './api';
  import {
    formatCreated,
    formatInteger,
    formatUsd,
    modeLabel,
    providerLabel,
  } from './format';
  import { statusLabel, statusTone } from './status';
  import { promptCacheBadgeLabel } from './promptCache';

  let { job }: { job: JobEntry } = $props();

  const promptCount = $derived(Object.keys(job.prompts).length);
  const formattedTotalUsd = $derived(formatUsd(job.estimated_total_usd));
  const hasPartialRows = $derived(
    promptCount > 0 && job.rows.length > 0 && job.rows.length < promptCount,
  );
</script>

<div class="row" style="justify-content: space-between; align-items: flex-start;">
  <div>
    <h2 style="margin-bottom: 2px;">{job.label || job.name}</h2>
    {#if job.description && job.description.trim()}
      <p class="job-description">{job.description}</p>
    {/if}
    <span class="muted">
      {providerLabel(job.provider)} · {modeLabel(job.mode, job.status)} · {job.model}{formattedTotalUsd ? ` · ca. ${formattedTotalUsd} USD` : ''}
    </span>
  </div>
  <span class={['badge', statusTone(job.status)]}>{statusLabel(job.status)}</span>
</div>

<div class="job-meta">
  <span class="job-meta-item">
    <span class="job-meta-label">Gestartet:</span>
    {formatCreated(job.created)}
  </span>
  <span class="job-meta-item">
    <span class="job-meta-label">Prompts:</span>
    {promptCount === 1 ? '1 Prompt' : `${formatInteger(promptCount)} Prompts`}{hasPartialRows ? ` (${formatInteger(job.rows.length)} von ${formatInteger(promptCount)} fertig)` : ''}
  </span>
  <span class="job-meta-item">
    <span class="job-meta-label">Denktiefe:</span>
    {job.think.trim() || 'unbekannt'}
  </span>
  <span class="job-meta-item">
    <span class="job-meta-label">Max. Ausgabe:</span>
    {job.max_out > 0 ? `${formatInteger(job.max_out)} Token` : 'unbekannt'}
  </span>
  <span class="job-meta-item">
    <span class="job-meta-label">Dateien:</span>
    {job.files.length > 0 ? job.files.join(', ') : 'keine'}
  </span>
  {#if job.cache}
    <span class="badge">{promptCacheBadgeLabel(job.provider)}</span>
  {/if}
  {#if job.code}
    <span class="badge">Code-Ausführung</span>
  {/if}
</div>
