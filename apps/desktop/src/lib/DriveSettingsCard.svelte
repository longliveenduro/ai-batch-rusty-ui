<script lang="ts">
  import { onMount } from 'svelte';
  import {
    connectDrive,
    disconnectDrive,
    driveConnectLabel,
    getDriveStatus,
    installDriveCredentials,
    isDriveReady,
    pickDriveCredentialsFile,
    type DriveStatus,
  } from './drive';

  let status = $state<DriveStatus | null>(null);
  let busy = $state(false);
  let message = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let reconnectHint = $state(false);

  const ready = $derived(isDriveReady(status));
  const connectBtnText = $derived(driveConnectLabel(status, reconnectHint));

  async function refresh() {
    status = await getDriveStatus();
  }

  onMount(() => {
    void refresh();
  });

  async function onPickCredentials() {
    message = null;
    try {
      const picked = await pickDriveCredentialsFile();
      if (!picked) return;
      busy = true;
      status = await installDriveCredentials(picked);
      reconnectHint = false;
      message = { kind: 'ok', text: 'credentials.json geprüft und sicher gespeichert (0600).' };
    } catch (err) {
      message = { kind: 'err', text: String(err) };
    } finally {
      busy = false;
    }
  }

  async function onConnect() {
    message = null;
    busy = true;
    try {
      status = await connectDrive();
      reconnectHint = false;
      message = {
        kind: 'ok',
        text: 'Google Drive verbunden. Das OAuth-Token liegt sicher im Ubuntu-Schlüsselbund.',
      };
    } catch (err) {
      reconnectHint = true;
      message = { kind: 'err', text: String(err) };
      await refresh();
    } finally {
      busy = false;
    }
  }

  async function onDisconnect() {
    message = null;
    busy = true;
    try {
      status = await disconnectDrive();
      reconnectHint = false;
      message = { kind: 'ok', text: 'Google-Drive-Token aus dem Schlüsselbund entfernt.' };
    } catch (err) {
      message = { kind: 'err', text: String(err) };
    } finally {
      busy = false;
    }
  }
</script>

<div class="card" data-testid="drive-settings-card">
  <h2>Google Drive (optional · OAuth2)</h2>
  <p class="muted" style="margin-top: 0;">
    Importiere PDFs sowie Google Docs, Slides und Sheets direkt in „Neue Anfrage“ und „Live-Chat“
    (Scope <code>drive.readonly</code>). OAuth-Tokens landen ausschließlich im Ubuntu-Schlüsselbund,
    niemals in SQLite, Logs oder einer <code>token.json</code>.
  </p>

  {#if status}
    <table class="price-table" style="margin-top: 10px;">
      <thead>
        <tr>
          <th>Eintrag</th>
          <th>Detail</th>
          <th>Status</th>
        </tr>
      </thead>
      <tbody>
        <tr>
          <td><code>credentials.json</code></td>
          <td style="text-align: right;"><code>{status.credentials_path}</code></td>
          <td style="text-align: right;">
            {#if status.credentials_configured}
              <span class="badge ok">eingerichtet</span>
            {:else if status.credentials_error}
              <span class="badge err">ungültig</span>
            {:else}
              <span class="badge warn">fehlt</span>
            {/if}
          </td>
        </tr>
        <tr>
          <td>OAuth-Token (Schlüsselbund)</td>
          <td style="text-align: right;">Scope <code>drive.readonly</code></td>
          <td style="text-align: right;">
            {#if ready}
              <span class="badge ok">verbunden</span>
            {:else if status.token_expired}
              <span class="badge warn">abgelaufen</span>
            {:else}
              <span class="badge">nicht angemeldet</span>
            {/if}
          </td>
        </tr>
      </tbody>
    </table>

    {#if status.credentials_error}
      <div class="notice err" style="margin-top: 10px;">{status.credentials_error}</div>
    {/if}

    <div class="row" style="margin-top: 10px;">
      <button type="button" class="btn" disabled={busy} onclick={onPickCredentials}>
        credentials.json auswählen…
      </button>
      {#if status.credentials_configured}
        <button type="button" class="btn primary" disabled={busy} onclick={onConnect}>
          {busy ? 'Bitte warten …' : connectBtnText}
        </button>
      {/if}
      {#if status.connected}
        <button type="button" class="btn danger" disabled={busy} onclick={onDisconnect}>
          Trennen
        </button>
      {/if}
    </div>
  {/if}

  <p class="muted options-hint" style="margin-top: 10px;">
    Einrichtung: In der Google Cloud Console die Drive API aktivieren, eine Google Auth Platform
    anlegen (bei „External“ im Status „Testing“ dich als Testnutzer eintragen),
    <code>drive.readonly</code> freigeben und einen OAuth-Client vom Typ „Desktop-App“ als
    <code>credentials.json</code> herunterladen. Im Status „Testing“ laufen Tokens nach 7 Tagen ab.
  </p>

  {#if message}
    <div class={['notice', message.kind]} style="margin-top: 10px;">{message.text}</div>
  {/if}
</div>
