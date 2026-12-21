<script lang="ts">
  import MarkdownView from './MarkdownView.svelte';
  import type { JobEntry } from './api';
  import { formatJobError, statusLabel, statusTone } from './status';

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
    actionBusy,
    actionMessage,
    geminiKeyConfigured,
    onCancel,
    onDelete,
    onPollNow,
    onReuse,
    onContinue,
    onUpdateDetails,
    onGenerateLabel,
  }: {
    job: JobEntry;
    isDemo: boolean;
    progressStep: string | undefined;
    pollError: PollErrorInfo | undefined;
    actionBusy: boolean;
    actionMessage: { kind: 'ok' | 'err' | 'warn'; text: string } | null;
    geminiKeyConfigured: boolean;
    onCancel: (name: string) => void;
    onDelete: (name: string) => void;
    onPollNow: (name: string) => void;
    onReuse: (name: string) => void;
    onContinue: (name: string, rowKey: string) => void;
    onUpdateDetails: (name: string, label: string, description: string) => void;
    onGenerateLabel: (name: string) => void;
  } = $props();

  let confirmingDelete = $state(false);
  let editingDetails = $state(false);
  let editLabel = $state('');
  let editDescription = $state('');
  let lastJobName = $state('');
  let syncedLabel = $state('');
  let syncedDescription = $state('');

  $effect(() => {
    const nextDescription = job.description ?? '';
    if (job.name !== lastJobName) {
      lastJobName = job.name;
      confirmingDelete = false;
      editingDetails = false;
      editLabel = job.label;
      editDescription = nextDescription;
      syncedLabel = job.label;
      syncedDescription = nextDescription;
      return;
    }
    if (job.label !== syncedLabel) {
      if (editLabel === syncedLabel) {
        editLabel = job.label;
      }
      syncedLabel = job.label;
    }
    if (nextDescription !== syncedDescription) {
      if (editDescription === syncedDescription) {
        editDescription = nextDescription;
      }
      syncedDescription = nextDescription;
    }
  });

  function saveDetails() {
    const submittedLabel = editLabel;
    const submittedDescription = editDescription;
    if (!submittedLabel.trim()) {
      editLabel = job.label;
    }
    onUpdateDetails(job.name, submittedLabel, submittedDescription);
  }

  function formatSize(bytes: number | null): string {
    if (bytes === null) return '';
    if (bytes < 1024) return `${bytes} B`;
    return `${(bytes / 1024).toFixed(1)} KB`;
  }
</script>

<div class="row" style="justify-content: space-between; align-items: flex-start;">
  <div>
    <h2 style="margin-bottom: 2px;">{job.label || job.name}</h2>
    {#if job.description && job.description.trim()}
      <p class="job-description">{job.description}</p>
    {/if}
    <span class="muted">
      {job.provider} · {job.mode} · {job.model}
      {#if job.estimated_total_usd}
        · ca. {job.estimated_total_usd} USD
      {/if}
    </span>
  </div>
  <span class={['badge', statusTone(job.status)]}>{statusLabel(job.status)}</span>
</div>

{#if !isDemo}
  <div class="row" style="margin-top: 12px;">
    {#if job.status === 'running'}
      <button type="button" class="btn" disabled={actionBusy} onclick={() => onCancel(job.name)}>
        Abbrechen
      </button>
    {/if}
    <button type="button" class="btn" disabled={actionBusy} onclick={() => onReuse(job.name)}>
      Eingaben übernehmen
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
    <div class="details-editor">
      <div class="field">
        <label for="edit-job-label">Name</label>
        <input id="edit-job-label" type="text" bind:value={editLabel} />
      </div>
      <div class="field">
        <label for="edit-job-description">Beschreibung (optional)</label>
        <textarea
          id="edit-job-description"
          rows="3"
          placeholder="Freier Text, den die Suche mit durchsucht …"
          bind:value={editDescription}
        ></textarea>
      </div>
      <div class="row">
        <button type="button" class="btn primary" disabled={actionBusy} onclick={saveDetails}>
          Speichern
        </button>
        <button
          type="button"
          class="btn"
          disabled={actionBusy || !geminiKeyConfigured}
          title={geminiKeyConfigured
            ? 'Erzeugt den Namen neu mit den Einstellungen aus „Namen der Einträge“ (Seitenleiste).'
            : 'Dafür fehlt der Gemini API-Key (Tab „Import & Einstellungen“).'}
          onclick={() => onGenerateLabel(job.name)}
        >
          Name aus dem Prompt erzeugen
        </button>
        <button type="button" class="btn" onclick={() => (editingDetails = false)}>
          Schließen
        </button>
      </div>
      {#if !geminiKeyConfigured}
        <p class="muted" style="margin: 0;">
          Für das Erzeugen fehlt der Gemini API-Key (Tab „Import & Einstellungen“).
        </p>
      {/if}
    </div>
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

{#if job.rows.length === 0 && job.status === 'running'}
  <p class="muted" style="margin-top: 14px;">
    Job läuft beim Anbieter – Status wird alle 10 Sekunden im Hintergrund geprüft.
  </p>
{/if}

{#each job.rows as row (row.key)}
  <div style="margin-top: 16px; padding-top: 12px; border-top: 1px solid var(--border);">
    <p class="muted" style="margin: 0 0 8px;">
      <strong>{row.key}</strong> · Prompt: {row.prompt}
    </p>
    {#if row.text}
      <MarkdownView markdown={row.text} />
    {:else}
      <p class="muted">(Kein Textinhalt in dieser Zeile)</p>
    {/if}
    <div class="row" style="justify-content: space-between; margin-top: 10px;">
      <p class="muted" style="margin: 0;">
        Token: In {row.usage.input} · Cache {row.usage.cached} · Denk {row.usage.thinking}
        · Out {row.usage.output} · Tool {row.usage.tool}
      </p>
      {#if !isDemo}
        <button
          type="button"
          class="btn"
          disabled={actionBusy || !row.text.trim()}
          onclick={() => onContinue(job.name, row.key)}
        >
          Gespräch fortsetzen
        </button>
      {/if}
    </div>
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
  </div>
{/each}
