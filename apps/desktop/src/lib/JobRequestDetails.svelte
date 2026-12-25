<script lang="ts">
  import VerbatimTextBox from './VerbatimTextBox.svelte';
  import type { JobEntry } from './api';
  import { formatInteger, formatNumberedFiles } from './format';
  import { orderedPromptEntries, parseConversation } from './talk';

  let { job }: { job: JobEntry } = $props();

  let open = $state(false);
  let lastJobName: string | null = null;

  $effect(() => {
    if (job.name !== lastJobName) {
      lastJobName = job.name;
      open = false;
    }
  });

  const promptEntries = $derived(
    orderedPromptEntries(job.prompts).map(([key, text]) => ({
      key,
      text,
      turnsCount: parseConversation(text).turns.length,
    })),
  );
  const hasSystem = $derived(job.system.trim().length > 0);
  const filesSummary = $derived(
    job.files.length === 1 ? '1 Datei' : `${formatInteger(job.files.length)} Dateien`,
  );
  const promptsSummary = $derived(
    promptEntries.length === 1 ? '1 Prompt' : `${formatInteger(promptEntries.length)} Prompts`,
  );
</script>

<details class="request-details" bind:open>
  <summary class="request-details-summary">
    <span class="details-title">Gesendete Anfrage im Detail</span>
    <span class="muted">
      {filesSummary} · {hasSystem ? 'mit Systemanweisung' : 'ohne Systemanweisung'} · {promptsSummary}
    </span>
  </summary>

  {#if open}
    <div class="request-details-body">
      <p class="request-files">
        <strong>Dateien</strong> (Reihenfolge in jeder Anfrage): {formatNumberedFiles(job.files)}
      </p>

      <div class="request-section">
        <div class="request-section-title">Systemanweisung</div>
        {#if hasSystem}
          <VerbatimTextBox
            text={job.system}
            label="Systemanweisung"
            copyAriaLabel="Systemanweisung kopieren"
          />
        {:else}
          <p class="muted" style="margin: 0;">Keine Systemanweisung.</p>
        {/if}
      </div>

      {#if promptEntries.length === 0}
        <p class="muted" style="margin: 0;">Keine Prompts hinterlegt.</p>
      {:else}
        {#each promptEntries as entry (entry.key)}
          <div class="request-section">
            <div class="request-section-title">{entry.key}</div>
            {#if entry.turnsCount > 0}
              <p class="muted" style="margin: 0;">
                Setzt ein früheres Gespräch fort: Der Prompt enthält den Verlauf von
                {formatInteger(entry.turnsCount)} Runde(n) vor dem neuen Prompt.
              </p>
            {/if}
            <VerbatimTextBox
              text={entry.text}
              label={entry.key}
              copyAriaLabel={`Prompt ${entry.key} kopieren`}
            />
          </div>
        {/each}
      {/if}
    </div>
  {/if}
</details>
