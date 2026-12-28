<script lang="ts">
  import JobCostSummary from './JobCostSummary.svelte';
  import JobDetailsEditor from './JobDetailsEditor.svelte';
  import JobMetaBar from './JobMetaBar.svelte';
  import JobRequestDetails from './JobRequestDetails.svelte';
  import JobRowCard from './JobRowCard.svelte';
  import JobRunningStatus from './JobRunningStatus.svelte';
  import type { JobEntry, RowFile } from './api';
  import { formatJobError } from './status';

  export interface PollErrorInfo {
    errors: number;
    gave_up: boolean;
    message: string;
  }

  let {
    job,
    isDemo,
    progressStep,
    pollError,
    lastCheckedAt = undefined,
    actionBusy,
    actionMessage,
    geminiKeyConfigured,
    onCancel,
    onDelete,
    onPollNow,
    onReuse,
    onContinue,
    onStartLiveChat = () => {},
    onOpenLiveChat = () => {},
    onUpdateDetails,
    onGenerateLabel,
    onExportMarkdown,
    onArtifactUpdated,
  }: {
    job: JobEntry;
    isDemo: boolean;
    progressStep: string | undefined;
    pollError: PollErrorInfo | undefined;
    lastCheckedAt?: number;
    actionBusy: boolean;
    actionMessage: { kind: 'ok' | 'err' | 'warn'; text: string } | null;
    geminiKeyConfigured: boolean;
    onCancel: (name: string) => void;
    onDelete: (name: string) => void;
    onPollNow: (name: string) => void;
    onReuse: (name: string) => void;
    onContinue: (name: string, rowKey: string) => void;
    onStartLiveChat?: (name: string, rowKey: string) => void;
    onOpenLiveChat?: (name: string) => void;
    onUpdateDetails: (name: string, label: string, description: string) => void;
    onGenerateLabel: (name: string) => void;
    onExportMarkdown: (name: string, fileStem: string) => void;
    onArtifactUpdated?: (jobName: string, rowKey: string, file: RowFile) => void;
  } = $props();

  let confirmingDelete = $state(false);
  let editingDetails = $state(false);
  let lastJobName: string | null = null;

  $effect(() => {
    if (job.name !== lastJobName) {
      lastJobName = job.name;
      confirmingDelete = false;
      editingDetails = false;
    }
  });
</script>

<JobMetaBar {job} />

{#if !isDemo}
  <div class="row" style="margin-top: 12px;">
    {#if job.status === 'running' && job.mode !== 'live_chat'}
      <button type="button" class="btn" disabled={actionBusy} onclick={() => onCancel(job.name)}>
        Abbrechen
      </button>
    {/if}
    {#if job.mode === 'live_chat'}
      <button
        type="button"
        class="btn primary"
        disabled={actionBusy}
        onclick={() => onOpenLiveChat(job.name)}
      >
        Im Live-Chat öffnen
      </button>
    {/if}
    <button type="button" class="btn" disabled={actionBusy} onclick={() => onReuse(job.name)}>
      Eingaben übernehmen
    </button>
    <button
      type="button"
      class="btn"
      disabled={actionBusy || job.rows.length === 0 || job.status === 'submitting'}
      onclick={() => onExportMarkdown(job.name, job.file_stem)}
    >
      Als Markdown exportieren
    </button>
    <button
      type="button"
      class="btn"
      disabled={actionBusy || job.status === 'submitting'}
      onclick={() => (editingDetails = !editingDetails)}
    >
      Name und Beschreibung
    </button>
    {#if job.status !== 'submitting'}
      {#if confirmingDelete}
        <span class="muted">Eintrag samt lokalen Artefakten löschen?</span>
        <button
          type="button"
          class="btn danger"
          disabled={actionBusy}
          onclick={() => {
            confirmingDelete = false;
            onDelete(job.name);
          }}
        >
          Endgültig löschen
        </button>
        <button type="button" class="btn" onclick={() => (confirmingDelete = false)}>
          Abbrechen
        </button>
      {:else}
        <button
          type="button"
          class="btn danger"
          disabled={actionBusy}
          onclick={() => (confirmingDelete = true)}
        >
          Löschen
        </button>
      {/if}
    {/if}
  </div>

  {#if editingDetails && job.status !== 'submitting'}
    <JobDetailsEditor
      jobName={job.name}
      label={job.label}
      description={job.description}
      {actionBusy}
      {geminiKeyConfigured}
      onSave={onUpdateDetails}
      {onGenerateLabel}
      onClose={() => (editingDetails = false)}
    />
  {/if}
{/if}

{#if actionMessage}
  <div class={['notice', actionMessage.kind]} style="margin-top: 10px;">
    {actionMessage.text}
  </div>
{/if}

{#if job.status === 'submitting' && progressStep}
  <div class="notice warn" style="margin-top: 10px;">
    {progressStep}
  </div>
{/if}

{#if job.error}
  <div class="notice err" style="margin-top: 10px;">
    {formatJobError(job.error)}
  </div>
{/if}

{#if pollError}
  <div class={['notice', pollError.gave_up ? 'err' : 'warn']} style="margin-top: 10px;">
    <div>
      {#if pollError.gave_up}
        <strong>Automatische Prüfung gestoppt nach {pollError.errors} Fehlern in Folge:</strong>
      {:else}
        <strong>Abruffehler ({pollError.errors} in Folge):</strong>
      {/if}
      {pollError.message}
    </div>
    <div class="row" style="margin-top: 8px;">
      <button type="button" class="btn" disabled={actionBusy} onclick={() => onPollNow(job.name)}>
        Erneut prüfen
      </button>
    </div>
  </div>
{/if}

<JobRequestDetails {job} />

{#if job.status === 'running' && job.mode !== 'live_chat'}
  <JobRunningStatus {job} {lastCheckedAt} {isDemo} {actionBusy} {onPollNow} />
{/if}

<JobCostSummary {job} />

{#each job.rows as row (`${job.name}:${row.key}`)}
  <JobRowCard
    jobName={job.name}
    provider={job.provider}
    canRetryArtifacts={job.provider === 'claude' && job.status !== 'submitting' && job.status !== 'running'}
    {row}
    fallbackPrompt={job.prompts[row.key] ?? ''}
    rowUsd={job.rows_usd[row.key]}
    {isDemo}
    {actionBusy}
    onContinue={(rowKey) => onContinue(job.name, rowKey)}
    onStartLiveChat={(rowKey) => onStartLiveChat(job.name, rowKey)}
    onArtifactUpdated={(file) => onArtifactUpdated?.(job.name, row.key, file)}
  />
{/each}
