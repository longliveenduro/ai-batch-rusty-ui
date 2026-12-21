<script lang="ts">
  import { untrack } from 'svelte';

  let {
    jobName,
    label,
    description,
    actionBusy,
    geminiKeyConfigured,
    onSave,
    onGenerateLabel,
    onClose,
  }: {
    jobName: string;
    label: string;
    description: string | null;
    actionBusy: boolean;
    geminiKeyConfigured: boolean;
    onSave: (name: string, label: string, description: string) => void;
    onGenerateLabel: (name: string) => void;
    onClose: () => void;
  } = $props();

  let editLabel = $state('');
  let editDescription = $state('');
  let lastJobName: string | null = null;
  let syncedLabel = '';
  let syncedDescription = '';

  function syncDraft(current: string, synced: string, next: string): string {
    return current === synced ? next : current;
  }

  function resetEditorForJob(nextDescription: string) {
    lastJobName = jobName;
    editLabel = label;
    editDescription = nextDescription;
    syncedLabel = label;
    syncedDescription = nextDescription;
  }

  function syncExternalFields(nextDescription: string) {
    if (label !== syncedLabel) {
      editLabel = syncDraft(untrack(() => editLabel), syncedLabel, label);
      syncedLabel = label;
    }
    if (nextDescription !== syncedDescription) {
      editDescription = syncDraft(untrack(() => editDescription), syncedDescription, nextDescription);
      syncedDescription = nextDescription;
    }
  }

  $effect(() => {
    const nextDescription = description ?? '';
    if (jobName !== lastJobName) {
      resetEditorForJob(nextDescription);
      return;
    }
    syncExternalFields(nextDescription);
  });

  function saveDetails() {
    const submittedLabel = editLabel;
    const submittedDescription = editDescription;
    if (!submittedLabel.trim()) {
      editLabel = label;
    }
    onSave(jobName, submittedLabel, submittedDescription);
  }
</script>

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
      onclick={() => onGenerateLabel(jobName)}
    >
      Name aus dem Prompt erzeugen
    </button>
    <button type="button" class="btn" onclick={onClose}>
      Schließen
    </button>
  </div>
  {#if !geminiKeyConfigured}
    <p class="muted" style="margin: 0;">
      Für das Erzeugen fehlt der Gemini API-Key (Tab „Import & Einstellungen“).
    </p>
  {/if}
</div>
