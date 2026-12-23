<script lang="ts">
  import type { JobEntry } from './api';
  import { statusLabel, statusTone } from './status';

  let {
    jobs,
    selectedJobName,
    searchQuery = $bindable(''),
    storedCount,
    totalJobCount,
    hasActiveSearch,
    noSearchMatches,
    isShowingDemo,
    onSearchInput,
    onResetSearch,
    onSelectJob,
  }: {
    jobs: JobEntry[];
    selectedJobName: string | null;
    searchQuery: string;
    storedCount: number;
    totalJobCount: number;
    hasActiveSearch: boolean;
    noSearchMatches: boolean;
    isShowingDemo: boolean;
    onSearchInput: () => void;
    onResetSearch: () => void;
    onSelectJob: (name: string) => void;
  } = $props();

  const totalDisplayCount = $derived(Math.max(totalJobCount, storedCount));
</script>

<div class="card jobs-list-card">
  <h3>Verlauf</h3>
  <div class="field" style="margin-bottom: 10px;">
    <input
      type="text"
      placeholder="Verlauf durchsuchen…"
      title="Durchsucht Name, Beschreibung, Prompt, Modell, Datei und ID"
      aria-label="Verlauf durchsuchen (Name, Beschreibung, Prompt, Modell, Datei, ID)"
      bind:value={searchQuery}
      oninput={onSearchInput}
    />
  </div>
  {#if hasActiveSearch}
    <p class="muted" style="margin: 0 0 10px;">
      Treffer: {storedCount} von {totalDisplayCount} Einträgen.
    </p>
  {/if}
  <div class="jobs-list-scroll">
    {#each jobs as job (job.name)}
      <button
        type="button"
        class={['job-item', { selected: selectedJobName === job.name }]}
        onclick={() => onSelectJob(job.name)}
      >
        <strong>{job.label || job.name}</strong>
        <span class="row" style="justify-content: space-between; width: 100%;">
          <span class="muted">{job.model}</span>
          <span class={['badge', statusTone(job.status)]}>{statusLabel(job.status)}</span>
        </span>
      </button>
    {/each}
    {#if noSearchMatches}
      <div class="notice" style="margin-top: 0;">
        <p style="margin: 0 0 8px;">
          Kein Eintrag passt zu „{searchQuery.trim()}“.
        </p>
        <button type="button" class="btn" onclick={onResetSearch}>
          Suche zurücksetzen
        </button>
      </div>
    {:else if isShowingDemo}
      <p class="muted" style="margin: 2px 0 0;">
        Noch keine Einträge in SQLite – starte einen Lauf oder importiere eine bestehende
        <code>batch_jobs.json</code> im Tab „Import & Einstellungen“.
      </p>
    {/if}
  </div>
</div>
