<script lang="ts">
  import { pickFiles } from './api';
  import { basenameOf } from './status';

  let {
    files,
    problems,
    providerName,
    filesHint,
    onChange,
  }: {
    files: string[];
    problems: string[];
    providerName: string;
    filesHint: string;
    onChange: (next: string[]) => void;
  } = $props();

  let dialogError = $state('');

  async function onPick() {
    dialogError = '';
    try {
      const picked = await pickFiles();
      if (picked.length === 0) return;
      onChange([...new Set([...files, ...picked])]);
    } catch (err) {
      dialogError = String(err);
    }
  }

  function onRemove(path: string) {
    onChange(files.filter((item) => item !== path));
  }
</script>

<div class="attachment-bar">
  <div class="attachment-toolbar">
    <div class="attachment-controls">
      <button type="button" class="btn btn-compact" onclick={onPick}>Dateien auswählen…</button>
      {#if files.length > 0}
        <button type="button" class="btn btn-compact btn-ghost" onclick={() => onChange([])}>
          Alle entfernen
        </button>
        {#if problems.length === 0}
          <span class="badge ok">
            Alle {files.length} Dateityp(en) werden von {providerName} akzeptiert.
          </span>
        {/if}
      {:else}
        <span class="muted">Keine Datei angehängt</span>
      {/if}
    </div>
    <span class="attachment-hint muted" title="Google Drive Integration geplant für M5.">
      {filesHint} · Drive (M5)
    </span>
  </div>

  {#if files.length > 0}
    <ul class="file-chips">
      {#each files as path (path)}
        <li class="file-chip">
          <span class="file-chip-text" title={path}>
            <strong>{basenameOf(path)}</strong>
            <span class="file-chip-path muted">{path}</span>
          </span>
          <button
            type="button"
            class="chip-remove-btn"
            aria-label={`${basenameOf(path)} entfernen`}
            title="Entfernen"
            onclick={() => onRemove(path)}
          >
            ×
          </button>
        </li>
      {/each}
    </ul>
  {/if}

  {#if dialogError}
    <div class="notice err">{dialogError}</div>
  {/if}

  {#if problems.length > 0}
    <div class="notice err">
      {#each problems as problem, index (index)}
        <div>{problem}</div>
      {/each}
    </div>
  {/if}
</div>
