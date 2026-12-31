<script lang="ts">
  import { onMount } from 'svelte';
  import DriveSetupWizard from './DriveSetupWizard.svelte';
  import {
    collectDriveRefs,
    connectDrive,
    disconnectDrive,
    driveConnectLabel,
    driveKindLabel,
    driveRemoveCredentialsLabel,
    formatDriveDate,
    getDriveStatus,
    importDriveFiles,
    isDriveReady,
    listDriveFiles,
    removeDriveCredentials,
    shortDriveId,
    type DriveFileItem,
    type DriveStatus,
  } from './drive';

  let {
    onImported,
    onClose,
  }: {
    onImported: (paths: string[]) => void;
    onClose: () => void;
  } = $props();

  let status = $state<DriveStatus | null>(null);
  let files = $state<DriveFileItem[]>([]);
  let selectedIds = $state<string[]>([]);
  let searchTerm = $state('');
  let linksText = $state('');
  let busy = $state(false);
  let busyLabel = $state('');
  let errorMessage = $state('');
  let partialErrors = $state<string[]>([]);
  let reconnectHint = $state(false);

  const ready = $derived(isDriveReady(status));
  const pendingRefs = $derived(collectDriveRefs(selectedIds, linksText));
  const connectBtnText = $derived(driveConnectLabel(status, reconnectHint));

  async function refreshStatus() {
    status = await getDriveStatus();
  }

  async function loadList() {
    busy = true;
    busyLabel = 'Lade Drive-Liste …';
    errorMessage = '';
    try {
      files = await listDriveFiles(searchTerm);
    } catch (err) {
      errorMessage = String(err);
      reconnectHint = true;
      await refreshStatus();
    } finally {
      busy = false;
      busyLabel = '';
    }
  }

  async function initPanel() {
    busy = true;
    try {
      await refreshStatus();
      if (isDriveReady(status)) await loadList();
    } finally {
      busy = false;
    }
  }

  onMount(() => {
    void initPanel();
  });

  function onWizardConfigured(next: DriveStatus) {
    status = next;
    reconnectHint = false;
    errorMessage = '';
  }

  async function onRemoveCredentials() {
    errorMessage = '';
    busy = true;
    try {
      status = await removeDriveCredentials();
      reconnectHint = false;
    } catch (err) {
      errorMessage = String(err);
    } finally {
      busy = false;
    }
  }

  async function onConnect() {
    errorMessage = '';
    partialErrors = [];
    busy = true;
    busyLabel = 'Warte auf Freigabe im Browser …';
    try {
      status = await connectDrive();
      reconnectHint = false;
      if (isDriveReady(status)) await loadList();
    } catch (err) {
      errorMessage = String(err);
      await refreshStatus();
    } finally {
      busy = false;
      busyLabel = '';
    }
  }

  async function onDisconnect() {
    errorMessage = '';
    partialErrors = [];
    busy = true;
    try {
      status = await disconnectDrive();
      files = [];
      selectedIds = [];
      reconnectHint = false;
    } catch (err) {
      errorMessage = String(err);
    } finally {
      busy = false;
    }
  }

  function toggleSelection(id: string) {
    selectedIds = selectedIds.includes(id)
      ? selectedIds.filter((item) => item !== id)
      : [...selectedIds, id];
  }

  async function onImport() {
    if (pendingRefs.length === 0) return;
    errorMessage = '';
    partialErrors = [];
    busy = true;
    busyLabel = 'Importiere Dateien …';
    try {
      const result = await importDriveFiles(pendingRefs);
      const paths = result.imported.map((item) => item.local_path);
      if (paths.length > 0) onImported(paths);
      partialErrors = result.errors;
      selectedIds = [];
      if (result.errors.length === 0) linksText = '';
    } catch (err) {
      errorMessage = String(err);
      reconnectHint = true;
      await refreshStatus();
    } finally {
      busy = false;
      busyLabel = '';
    }
  }

  function onSearchKeydown(event: KeyboardEvent) {
    if (event.key === 'Enter') {
      event.preventDefault();
      void loadList();
    }
  }
</script>

<div class="drive-panel" data-testid="drive-picker">
  <div class="drive-panel-header">
    <strong>Google Drive (PDFs & Google-Dokumente)</strong>
    <div class="row" style="gap: 6px;">
      {#if ready}
        <button type="button" class="btn btn-compact btn-ghost" disabled={busy} onclick={onDisconnect}>
          Abmelden
        </button>
      {/if}
      <button type="button" class="btn btn-compact btn-ghost" onclick={onClose}>Schließen</button>
    </div>
  </div>

  {#if !status}
    <p class="muted" style="margin: 0;">Prüfe Google-Drive-Status …</p>
  {:else if !status.credentials_configured}
    <p class="muted" style="margin: 0;">
      Google Drive ist noch nicht eingerichtet (erwarteter Pfad:
      <code>{status.credentials_path}</code>). Die restliche App bleibt ohne Drive vollständig
      nutzbar.
    </p>
    {#if status.credentials_error}
      <div class="notice err">{status.credentials_error}</div>
    {/if}
    {#if status.custom_credentials_present}
      <div>
        <button type="button" class="btn btn-compact danger" disabled={busy} onclick={onRemoveCredentials}>
          {driveRemoveCredentialsLabel(status)}
        </button>
      </div>
    {/if}
    <DriveSetupWizard {status} compact={true} onConfigured={onWizardConfigured} />
  {:else if !ready}
    <p class="muted" style="margin: 0;">
      {#if status.token_expired}
        Die gespeicherte Google-Drive-Anmeldung ist abgelaufen (im Status „Testing“ nach 7 Tagen).
      {:else if status.credentials_source === 'embedded'}
        Direkt verbindbar über den eingebauten App-Client (ohne eigene
        <code>credentials.json</code>). Es wird nur Lesezugriff (<code>drive.readonly</code>)
        angefordert; das OAuth-Token wird ausschließlich im Ubuntu-Schlüsselbund gespeichert.
      {:else}
        Es wird nur Lesezugriff (<code>drive.readonly</code>) angefordert. Das OAuth-Token wird
        ausschließlich im Ubuntu-Schlüsselbund gespeichert.
      {/if}
    </p>
    <div class="row" style="gap: 8px;">
      <button type="button" class="btn btn-compact primary" disabled={busy} onclick={onConnect}>
        {busyLabel || connectBtnText}
      </button>
    </div>
  {:else}
    <div class="drive-search-row">
      <input
        type="text"
        aria-label="In Google Drive suchen"
        placeholder="Nach Dateinamen suchen…"
        bind:value={searchTerm}
        onkeydown={onSearchKeydown}
      />
      <button type="button" class="btn btn-compact" disabled={busy} onclick={loadList}>
        {busy ? 'Lädt …' : 'Aktualisieren'}
      </button>
    </div>

    {#if files.length === 0}
      <p class="muted" style="margin: 0;">
        Keine passenden PDFs oder Google-Docs/-Slides/-Sheets gefunden.
      </p>
    {:else}
      <ul class="drive-file-list">
        {#each files as item (item.id)}
          <li class="drive-file-row">
            <label class="drive-file-label">
              <input
                type="checkbox"
                checked={selectedIds.includes(item.id)}
                onchange={() => toggleSelection(item.id)}
              />
              <span class="drive-file-name">
                <strong>{item.name}</strong>
                <span class="muted">[{shortDriveId(item.id)}]</span>
              </span>
              <span class="drive-file-meta">
                <span class="badge">{driveKindLabel(item.kind)}</span>
                {#if item.will_export_as_pdf}
                  <span class="badge accent">PDF-Export</span>
                {/if}
                {#if item.modified_time}
                  <span class="muted">{formatDriveDate(item.modified_time)}</span>
                {/if}
              </span>
            </label>
          </li>
        {/each}
      </ul>
    {/if}

    <div class="field" style="gap: 4px;">
      <label for="drive-links-input">Oder Drive-Links / Datei-IDs einfügen (eine pro Zeile)</label>
      <textarea
        id="drive-links-input"
        rows="2"
        placeholder="https://drive.google.com/file/d/… oder Datei-ID"
        bind:value={linksText}
      ></textarea>
    </div>

    <div class="drive-panel-footer">
      <span class="muted">{busyLabel || 'Google-Dokumente werden als PDF exportiert.'}</span>
      <button
        type="button"
        class="btn btn-compact primary"
        disabled={pendingRefs.length === 0 || busy}
        onclick={onImport}
      >
        Auswahl hinzufügen ({pendingRefs.length})
      </button>
    </div>
  {/if}

  {#if errorMessage}
    <div class="notice err">
      <div>{errorMessage}</div>
      {#if status?.credentials_configured && ready}
        <button
          type="button"
          class="btn btn-compact"
          style="margin-top: 6px;"
          disabled={busy}
          onclick={onConnect}
        >
          Im Browser neu anmelden
        </button>
      {/if}
    </div>
  {/if}

  {#if partialErrors.length > 0}
    <div class="notice warn">
      {#each partialErrors as itemErr, index (index)}
        <div>{itemErr}</div>
      {/each}
    </div>
  {/if}
</div>
