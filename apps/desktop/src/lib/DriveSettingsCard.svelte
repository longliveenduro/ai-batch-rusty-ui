<script lang="ts">
  import { onMount } from 'svelte';
  import DriveSetupWizard from './DriveSetupWizard.svelte';
  import {
    connectDrive,
    disconnectDrive,
    driveConnectLabel,
    driveCredentialsBadge,
    driveCredentialsDetail,
    driveRemoveCredentialsLabel,
    driveWizardToggleLabel,
    getDriveStatus,
    isDriveReady,
    removeDriveCredentials,
    type DriveStatus,
  } from './drive';

  let status = $state<DriveStatus | null>(null);
  let busy = $state(false);
  let showWizard = $state(false);
  let message = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);
  let reconnectHint = $state(false);

  const ready = $derived(isDriveReady(status));
  const connectBtnText = $derived(driveConnectLabel(status, reconnectHint));
  const credBadge = $derived(status ? driveCredentialsBadge(status) : null);
  const wizardVisible = $derived(Boolean(status && (!status.credentials_configured || showWizard)));

  async function refresh() {
    status = await getDriveStatus();
  }

  onMount(() => {
    void refresh();
  });

  function onConfigured(next: DriveStatus, noticeText: string) {
    status = next;
    reconnectHint = false;
    showWizard = false;
    message = { kind: 'ok', text: noticeText };
  }

  async function runAction(
    action: () => Promise<DriveStatus>,
    okText: string,
    markReconnect = false,
  ) {
    message = null;
    busy = true;
    try {
      status = await action();
      reconnectHint = false;
      message = { kind: 'ok', text: okText };
    } catch (err) {
      if (markReconnect) reconnectHint = true;
      message = { kind: 'err', text: String(err) };
      await refresh();
    } finally {
      busy = false;
    }
  }

  function onConnect() {
    return runAction(
      connectDrive,
      'Google Drive verbunden. Das OAuth-Token liegt sicher im Ubuntu-Schlüsselbund.',
      true,
    );
  }

  function onDisconnect() {
    return runAction(disconnectDrive, 'Google-Drive-Token aus dem Schlüsselbund entfernt.');
  }

  function onRemoveCredentials() {
    const okText = status?.embedded_credentials_available
      ? 'Eigene credentials.json entfernt – integrierter App-Client ist wieder aktiv.'
      : 'Eigene credentials.json entfernt.';
    return runAction(removeDriveCredentials, okText);
  }
</script>

<div class="card" data-testid="drive-settings-card">
  <h2>Google Drive (optional · OAuth2)</h2>
  <p class="muted" style="margin-top: 0;">
    Importiere PDFs sowie Google Docs, Slides und Sheets direkt in „Neue Anfrage“ und „Live-Chat“
    (Scope <code>drive.readonly</code>). OAuth-Tokens landen ausschließlich im Ubuntu-Schlüsselbund,
    niemals in SQLite, Logs oder einer <code>token.json</code>.
  </p>

  {#if status && credBadge}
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
          <td>OAuth-Client</td>
          <td style="text-align: right;"><code>{driveCredentialsDetail(status)}</code></td>
          <td style="text-align: right;">
            <span class={['badge', credBadge.tone]}>{credBadge.label}</span>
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
      {#if status.credentials_configured}
        <button
          type="button"
          class="btn"
          disabled={busy}
          onclick={() => (showWizard = !showWizard)}
        >
          {showWizard ? 'Einrichtung schließen' : driveWizardToggleLabel(status)}
        </button>
      {/if}
      {#if status.custom_credentials_present}
        <button type="button" class="btn danger" disabled={busy} onclick={onRemoveCredentials}>
          {driveRemoveCredentialsLabel(status)}
        </button>
      {/if}
    </div>

    {#if wizardVisible}
      <div style="margin-top: 12px;">
        <DriveSetupWizard {status} {onConfigured} />
      </div>
    {/if}
  {/if}

  <p class="muted options-hint" style="margin-top: 10px;">
    Hinweis: Im Google-Auth-Status „Testing“ laufen OAuth-Tokens nach 7 Tagen ab; eigene
    Credentials werden kompatibel zu <code>ai-batch-ui</code> als <code>credentials.json</code>
    (<code>0600</code>) abgelegt.
  </p>

  {#if message}
    <div class={['notice', message.kind]} style="margin-top: 10px;">{message.text}</div>
  {/if}
</div>
