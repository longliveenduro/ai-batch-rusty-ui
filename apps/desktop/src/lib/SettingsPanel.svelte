<script lang="ts">
  import DriveSettingsCard from './DriveSettingsCard.svelte';
  import NotificationSettingsCard from './NotificationSettingsCard.svelte';
  import type { AppInfo, KeyStatus, ProviderId, ProviderSpec } from './api';
  import type { SettingsNotice } from './jobState';

  let {
    providers,
    keyStatuses,
    appInfo,
    settingsMessage,
    notificationsEnabled,
    onNotificationsEnabledChange,
    onSaveKey,
    onDeleteKey,
    onImportLegacy,
  }: {
    providers: ProviderSpec[];
    keyStatuses: KeyStatus[];
    appInfo: AppInfo | null;
    settingsMessage: SettingsNotice | null;
    notificationsEnabled: boolean;
    onNotificationsEnabledChange: (enabled: boolean) => void;
    onSaveKey: (provider: ProviderId, value: string) => Promise<boolean>;
    onDeleteKey: (provider: ProviderId) => void | Promise<void>;
    onImportLegacy: (path: string) => void | Promise<void>;
  } = $props();

  let apiKeyProvider = $state<ProviderId>('gemini');
  let apiKeyInput = $state('');
  let legacyPath = $state('');

  async function handleSaveKey() {
    const saved = await onSaveKey(apiKeyProvider, apiKeyInput);
    if (saved) {
      apiKeyInput = '';
    }
  }
</script>

<div class="card">
  <h2>API-Keys (Ubuntu Schlüsselbund / Secret Service)</h2>
  <p class="muted" style="margin-top: 0;">
    Schlüssel werden verschlüsselt im GNOME Keyring abgelegt – niemals in SQLite oder im Protokoll.
    Alternativ liest die App Umgebungsvariablen (<code>GEMINI_API_KEY</code>,
    <code>OPENAI_API_KEY</code>, <code>ANTHROPIC_API_KEY</code>).
  </p>

  <div class="grid-2" style="margin-top: 10px;">
    <div class="field">
      <label for="key-provider">Anbieter</label>
      <select id="key-provider" bind:value={apiKeyProvider}>
        {#each providers as spec (spec.provider)}
          <option value={spec.provider}>{spec.display_name}</option>
        {/each}
      </select>
    </div>
    <div class="field">
      <label for="key-value">API-Key</label>
      <input
        id="key-value"
        type="password"
        placeholder="Key eingeben…"
        bind:value={apiKeyInput}
      />
    </div>
  </div>

  {#if apiKeyProvider === 'gemini'}
    <p class="muted options-hint" style="margin-top: 8px;" data-testid="gemini-pro-hint">
      <strong>Hinweis zu Google AI Pro:</strong> Ein direkter Google-Konto-Login deckt das
      Consumer-Abo laut Google-Nutzungsbedingungen nicht für Drittanbieter-Apps ab. Mit einem
      privaten Google-AI-Pro-Abo lassen sich jedoch die enthaltenen monatlichen 10-USD-Credits über
      <code>aistudio.google.com</code> (Prepay-Billing) mit einem normalen Gemini-API-Key nutzen.
    </p>
  {/if}

  <div class="row" style="margin-top: 10px;">
    <button type="button" class="btn primary" onclick={handleSaveKey}>
      Im Schlüsselbund speichern
    </button>
    <button type="button" class="btn danger" onclick={() => onDeleteKey(apiKeyProvider)}>
      Entfernen
    </button>
  </div>

  <table class="price-table" style="margin-top: 14px;">
    <thead>
      <tr>
        <th>Anbieter</th>
        <th>Env-Variable</th>
        <th>Status</th>
      </tr>
    </thead>
    <tbody>
      {#each keyStatuses as status (status.provider)}
        <tr>
          <td>{status.display_name}</td>
          <td style="text-align: right;"><code>{status.env_var_name}</code></td>
          <td style="text-align: right;">
            {#if status.configured}
              <span class="badge ok">{status.source}</span>
            {:else}
              <span class="badge warn">fehlt</span>
            {/if}
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
</div>

<DriveSettingsCard />

<NotificationSettingsCard enabled={notificationsEnabled} onToggle={onNotificationsEnabledChange} />

<div class="card">
  <h2>Migration aus <code>ai-batch-ui</code></h2>
  <p class="muted" style="margin-top: 0;">
    Importiere eine vorhandene <code>data/batch_jobs.json</code> in die lokale SQLite-Datenbank.
    <code>prices.toml</code> wird automatisch aus dem Konfigurationsordner gelesen.
  </p>
  <div class="field">
    <label for="legacy-path">Pfad zu <code>batch_jobs.json</code></label>
    <input
      id="legacy-path"
      type="text"
      placeholder="/pfad/zu/ai-batch-ui/data/batch_jobs.json"
      bind:value={legacyPath}
    />
  </div>
  <div class="row" style="margin-top: 10px;">
    <button
      type="button"
      class="btn primary"
      disabled={!legacyPath.trim()}
      onclick={() => onImportLegacy(legacyPath.trim())}
    >
      Nach SQLite importieren
    </button>
  </div>
</div>

{#if settingsMessage}
  <div
    class={[
      'notice',
      { ok: settingsMessage.kind === 'ok', err: settingsMessage.kind === 'err' },
    ]}
  >
    {settingsMessage.text}
  </div>
{/if}

{#if appInfo}
  <div class="card">
    <h3>Lokale Pfade</h3>
    <p class="muted" style="margin: 0;">
      Konfiguration: <code>{appInfo.config_dir}</code><br />
      Preisdatei: <code>{appInfo.prices_file}</code><br />
      Google Drive (optional): <code>{appInfo.credentials_file}</code><br />
      SQLite-Datenbank: <code>{appInfo.db_file}</code>
    </p>
  </div>
{/if}
