<script lang="ts">
  import { onMount } from 'svelte';
  import { isTauriRuntime } from './api';
  import {
    discoverDriveCredentials,
    formatCandidateDate,
    installDriveCredentials,
    installDriveCredentialsJson,
    installDriveCredentialsPair,
    openDriveSetupPage,
    pickDriveCredentialsFile,
    type DriveCredentialCandidate,
    type DriveSetupPage,
    type DriveStatus,
  } from './drive';

  type WizardMode = 'pair' | 'json';

  const SETUP_STEPS: { page: DriveSetupPage; label: string }[] = [
    { page: 'enable_drive_api', label: '1. Drive API aktivieren' },
    { page: 'auth_platform_overview', label: '2. Google Auth Platform einrichten' },
    { page: 'auth_platform_audience', label: '3. Testnutzer eintragen' },
    { page: 'auth_platform_clients', label: '4. Desktop-OAuth-Client anlegen' },
  ];

  let {
    status,
    compact = false,
    onConfigured,
  }: {
    status: DriveStatus;
    compact?: boolean;
    onConfigured: (next: DriveStatus, noticeText: string) => void;
  } = $props();

  let mode = $state<WizardMode>('pair');
  let candidates = $state<DriveCredentialCandidate[]>([]);
  let searchedOnce = $state(false);
  let busy = $state(false);
  let wizardError = $state('');
  let clientIdInput = $state('');
  let clientSecretInput = $state('');
  let projectIdInput = $state('');
  let jsonInput = $state('');
  let dropActive = $state(false);

  const searchBtnLabel = $derived(searchedOnce ? 'Erneut suchen' : 'In Downloads suchen');
  const pairValid = $derived(
    clientIdInput.trim().length > 0 && clientSecretInput.trim().length > 0,
  );
  const jsonValid = $derived(jsonInput.trim().length > 0);

  async function scanCandidates(showErrors: boolean) {
    if (!isTauriRuntime()) return;
    wizardError = '';
    try {
      candidates = await discoverDriveCredentials();
      searchedOnce = true;
    } catch (err) {
      if (showErrors) wizardError = String(err);
    }
  }

  onMount(() => {
    void scanCandidates(false);
  });

  async function runInstall(action: () => Promise<DriveStatus>, noticeText: string) {
    wizardError = '';
    busy = true;
    try {
      const next = await action();
      onConfigured(next, noticeText);
      return true;
    } catch (err) {
      wizardError = String(err);
      return false;
    } finally {
      busy = false;
    }
  }

  async function onPickFile() {
    wizardError = '';
    try {
      const picked = await pickDriveCredentialsFile();
      if (!picked) return;
      await runInstall(
        () => installDriveCredentials(picked),
        'credentials.json geprüft und sicher gespeichert (0600).',
      );
    } catch (err) {
      wizardError = String(err);
    }
  }

  async function onUseCandidate(candidate: DriveCredentialCandidate) {
    await runInstall(
      () => installDriveCredentials(candidate.path),
      `„${candidate.file_name}“ übernommen und sicher gespeichert (0600).`,
    );
  }

  async function onSavePair() {
    const ok = await runInstall(
      () => installDriveCredentialsPair(clientIdInput, clientSecretInput, projectIdInput),
      'credentials.json aus Client-ID & Secret erzeugt (0600).',
    );
    if (ok) {
      clientSecretInput = '';
    }
  }

  async function onSaveJson() {
    const ok = await runInstall(
      () => installDriveCredentialsJson(jsonInput),
      'Eingefügte credentials.json geprüft und sicher gespeichert (0600).',
    );
    if (ok) {
      jsonInput = '';
    }
  }

  function onDragOver(event: DragEvent) {
    event.preventDefault();
    dropActive = true;
  }

  function onDragLeave() {
    dropActive = false;
  }

  async function onDropJson(event: DragEvent) {
    event.preventDefault();
    dropActive = false;
    const file = event.dataTransfer?.files?.[0];
    if (!file) return;
    wizardError = '';
    try {
      jsonInput = await file.text();
    } catch (err) {
      wizardError = String(err);
    }
  }

  async function onOpenStep(page: DriveSetupPage) {
    wizardError = '';
    try {
      await openDriveSetupPage(page);
    } catch (err) {
      wizardError = String(err);
    }
  }
</script>

<div class="drive-wizard" data-testid="drive-setup-wizard">
  <div class="row" style="gap: 8px;">
    <button type="button" class="btn btn-compact" disabled={busy} onclick={onPickFile}>
      credentials.json auswählen…
    </button>
    <button
      type="button"
      class="btn btn-compact"
      disabled={busy}
      onclick={() => scanCandidates(true)}
    >
      {searchBtnLabel}
    </button>
  </div>

  {#if candidates.length > 0}
    <div class="drive-candidates" data-testid="drive-candidates">
      <div class="muted" style="font-weight: 600;">Gefundene Desktop-OAuth-Dateien:</div>
      <ul class="drive-candidate-list">
        {#each candidates as item (item.path)}
          <li class="drive-candidate-row">
            <div class="drive-candidate-meta">
              <strong>{item.file_name}</strong>
              <span class="badge">{item.source_label}</span>
              <code class="muted">{item.client_id_preview}</code>
              {#if item.project_id}
                <span class="muted">{item.project_id}</span>
              {/if}
              {#if item.modified_secs}
                <span class="muted">{formatCandidateDate(item.modified_secs)}</span>
              {/if}
            </div>
            <button
              type="button"
              class="btn btn-compact primary"
              disabled={busy}
              onclick={() => onUseCandidate(item)}
            >
              Übernehmen
            </button>
          </li>
        {/each}
      </ul>
    </div>
  {:else if searchedOnce}
    <p class="muted options-hint">
      Keine gültige Desktop-<code>credentials.json</code> in Downloads, Dokumenten oder
      <code>ai-batch-ui</code> gefunden.
    </p>
  {/if}

  <div class="drive-wizard-modes" role="tablist" aria-label="Eingabemodus für Drive-Credentials">
    <button
      type="button"
      role="tab"
      aria-selected={mode === 'pair'}
      class={{ active: mode === 'pair' }}
      onclick={() => (mode = 'pair')}
    >
      Client-ID & Secret
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={mode === 'json'}
      class={{ active: mode === 'json' }}
      onclick={() => (mode = 'json')}
    >
      JSON einfügen
    </button>
  </div>

  {#if mode === 'pair'}
    <div class={compact ? 'drive-pair-grid-compact' : 'grid-2'}>
      <div class="field">
        <label for={compact ? 'drive-cid-compact' : 'drive-cid'}>OAuth Client-ID</label>
        <input
          id={compact ? 'drive-cid-compact' : 'drive-cid'}
          type="text"
          placeholder="123456.apps.googleusercontent.com"
          bind:value={clientIdInput}
        />
      </div>
      <div class="field">
        <label for={compact ? 'drive-sec-compact' : 'drive-sec'}>Client-Secret</label>
        <input
          id={compact ? 'drive-sec-compact' : 'drive-sec'}
          type="password"
          placeholder="GOCSPX-…"
          bind:value={clientSecretInput}
        />
      </div>
    </div>
    {#if !compact}
      <div class="field">
        <label for="drive-project-id">Projekt-ID (optional)</label>
        <input
          id="drive-project-id"
          type="text"
          placeholder="mein-gcp-projekt"
          bind:value={projectIdInput}
        />
      </div>
    {/if}
    <div class="row">
      <button
        type="button"
        class="btn btn-compact primary"
        disabled={busy || !pairValid}
        onclick={onSavePair}
      >
        Speichern (credentials.json erzeugen)
      </button>
    </div>
  {:else}
    <div class="field">
      <label for={compact ? 'drive-json-compact' : 'drive-json'}>
        JSON-Inhalt einfügen oder <code>.json</code>-Datei hier ablegen
      </label>
      <textarea
        id={compact ? 'drive-json-compact' : 'drive-json'}
        class={['drive-json-input', { 'drive-dropzone-active': dropActive }]}
        rows={compact ? 3 : 5}
        placeholder={'{"installed":{"client_id":"…","client_secret":"…"}}'}
        bind:value={jsonInput}
        ondragover={onDragOver}
        ondragleave={onDragLeave}
        ondrop={onDropJson}
      ></textarea>
    </div>
    <div class="row">
      <button
        type="button"
        class="btn btn-compact primary"
        disabled={busy || !jsonValid}
        onclick={onSaveJson}
      >
        JSON prüfen & speichern
      </button>
    </div>
  {/if}

  <details class="drive-steps" open={!status.credentials_configured && !compact}>
    <summary class="drive-steps-summary">
      <span class="details-title">Google Cloud Einrichtung (4 Schritte · Direktlinks)</span>
    </summary>
    <p class="muted options-hint">
      Erstelle einmalig einen OAuth-Client vom Typ <strong>„Desktop-App“</strong> (Scope
      <code>drive.readonly</code>). Die Links öffnen direkt die passende Google-Cloud-Seite im
      Browser.
    </p>
    <div class="drive-step-grid">
      {#each SETUP_STEPS as step (step.page)}
        <button
          type="button"
          class="btn btn-compact btn-ghost drive-step-btn"
          disabled={busy}
          onclick={() => onOpenStep(step.page)}
        >
          {step.label} ↗
        </button>
      {/each}
    </div>
  </details>

  {#if wizardError}
    <div class="notice err">{wizardError}</div>
  {/if}
</div>
