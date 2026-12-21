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
      const merged = [...files];
      for (const path of picked) {
        if (!merged.includes(path)) {
          merged.push(path);
        }
      }
      onChange(merged);
    } catch (err) {
      dialogError = String(err);
    }
  }

  function onRemove(path: string) {
    onChange(files.filter((item) => item !== path));
  }
</script>

<div class="field" style="margin-top: 12px;">
  <span class="field-label">Eingabedateien ({filesHint})</span>
  <div class="row">
    <button type="button" class="btn" onclick={onPick}>Dateien auswählen…</button>
    {#if files.length > 0}
      <button type="button" class="btn" onclick={() => onChange([])}>Alle entfernen</button>
    {/if}
    <span class="muted">Google Drive Integration geplant für M5.</span>
  </div>

  {#if files.length > 0}
    <ul class="file-list">
      {#each files as path (path)}
        <li class="file-item">
          <div>
            <strong>{basenameOf(path)}</strong>
            <span class="muted" style="display: block;">{path}</span>
          </div>
          <button
            type="button"
            class="copy-btn"
            aria-label={`${basenameOf(path)} entfernen`}
            onclick={() => onRemove(path)}
          >
            Entfernen
          </button>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="muted" style="margin: 2px 0 0;">
      Keine Datei angehängt: Die Prompts werden ohne Datei gesendet.
    </p>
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
  {:else if files.length > 0}
    <div class="notice ok">
      Alle {files.length} Dateityp(en) werden von {providerName} akzeptiert.
    </div>
  {/if}
</div>
