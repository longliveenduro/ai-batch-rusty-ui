<script lang="ts">
  import type {
    ExecutionMode,
    KeyStatus,
    ModelItem,
    ModelPricingOverview,
    ProviderId,
    ProviderSpec,
  } from './api';

  import { formatBrandSubtitle } from './format';
  import { describeAutoNamingBadge } from './naming';

  let {
    appVersion,
    providers,
    selectedProvider,
    currentProvider,
    selectedMode,
    models,
    selectedModel,
    pricing,
    pricesAsOf,
    currentKeyStatus,
    nameThinkLevels,
    defaultNameModelPlaceholder,
    geminiKeyConfigured,
    autoName = $bindable(),
    nameModel = $bindable(),
    nameThink = $bindable(),
    onProviderChange,
    onModeChange,
    onModelChange,
  }: {
    appVersion: string;
    providers: ProviderSpec[];
    selectedProvider: ProviderId;
    currentProvider: ProviderSpec | null;
    selectedMode: ExecutionMode;
    models: ModelItem[];
    selectedModel: string;
    pricing: ModelPricingOverview | null;
    pricesAsOf: string | null;
    currentKeyStatus: KeyStatus | null;
    nameThinkLevels: readonly string[];
    defaultNameModelPlaceholder: string;
    geminiKeyConfigured: boolean;
    autoName: boolean;
    nameModel: string;
    nameThink: string;
    onProviderChange: (provider: ProviderId) => void;
    onModeChange: (mode: ExecutionMode) => void;
    onModelChange: (model: string) => void;
  } = $props();

  const keySourceLabel = $derived(
    currentKeyStatus?.source === 'keyring' ? 'Schlüsselbund' : currentKeyStatus?.source,
  );
  const namingBadge = $derived(describeAutoNamingBadge(autoName, geminiKeyConfigured));
  const brandSubtitle = $derived(formatBrandSubtitle(appVersion));
</script>

<aside class="sidebar">
  <div class="brand">
    <div class="brand-badge">AB</div>
    <div>
      <h1>AI Batch Rusty UI</h1>
      <span data-testid="app-brand-subtitle">{brandSubtitle}</span>
    </div>
  </div>

  <div class="field">
    <label for="provider-select">Anbieter</label>
    <div class="segmented" id="provider-select">
      {#each providers as spec (spec.provider)}
        <button
          type="button"
          class={{ active: selectedProvider === spec.provider }}
          onclick={() => onProviderChange(spec.provider)}
        >
          {spec.display_name}
        </button>
      {/each}
    </div>
  </div>

  <div class="field">
    <label for="mode-select">Betriebsart</label>
    <select
      id="mode-select"
      value={selectedMode}
      onchange={(e) => onModeChange((e.currentTarget as HTMLSelectElement).value as ExecutionMode)}
    >
      <option value="batch">Batch (50 % Rabatt)</option>
      {#if currentProvider?.has_background}
        <option value="background">Hintergrund (Long Decode, Standardpreis)</option>
      {/if}
      <option value="live_chat">Live-Chat (Streaming, Standardpreis)</option>
    </select>
  </div>

  <div class="field">
    <label for="model-select">Modell</label>
    <select
      id="model-select"
      value={selectedModel}
      onchange={(e) => onModelChange((e.currentTarget as HTMLSelectElement).value)}
    >
      {#each models as item (item.name)}
        <option value={item.name}>
          {item.name}{item.best ? ' ★' : ''}{item.custom ? ' (eigen)' : ''}
        </option>
      {/each}
    </select>
  </div>

  <div class="card sidebar-card">
    <h3>Kosten (USD / 1 Mio. Token)</h3>
    {#if pricing}
      <table class="price-table">
        <thead>
          <tr>
            <th>Tarif</th>
            <th>In</th>
            <th>Out</th>
            <th>Cache</th>
          </tr>
        </thead>
        <tbody>
          {#each pricing.rows as row (row.label)}
            <tr>
              <td>{row.label}</td>
              <td>{row.input}</td>
              <td>{row.output}</td>
              <td>{row.cache}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      {#if pricesAsOf}
        <p class="muted sidebar-card-note">
          Stand: {pricesAsOf} · inkl. Denk-Token
        </p>
      {/if}
    {:else}
      <p class="muted sidebar-card-note">Kein Preis hinterlegt.</p>
    {/if}
  </div>

  <div class="card sidebar-card">
    <div class="sidebar-card-head">
      <h3>API-Key-Status</h3>
      {#if currentKeyStatus?.configured}
        <span class="badge ok">
          Konfiguriert ({keySourceLabel})
        </span>
      {:else}
        <span class="badge warn">Nicht gesetzt ({currentProvider?.env_var_name})</span>
      {/if}
    </div>
    <p class="muted sidebar-card-note">
      Verwaltung im Tab „Import & Einstellungen“.
    </p>
  </div>

  <details class="card sidebar-card sidebar-details">
    <summary class="sidebar-details-summary">
      <span class="details-title">Namen der Einträge</span>
      <span class={['badge', namingBadge.tone || undefined]}>{namingBadge.label}</span>
    </summary>
    <div class="sidebar-details-body">
      <label class="checkbox-row">
        <input id="auto-name-checkbox" type="checkbox" bind:checked={autoName} />
        <span>Name aus dem Prompt erzeugen</span>
      </label>
      <div class="field">
        <label for="name-model-input">Modell für die Namen</label>
        <input
          id="name-model-input"
          type="text"
          placeholder={defaultNameModelPlaceholder}
          bind:value={nameModel}
        />
      </div>
      <div class="field">
        <label for="name-think-select">Denktiefe für die Namen</label>
        <select id="name-think-select" bind:value={nameThink}>
          {#each nameThinkLevels as level (level)}
            <option value={level}>{level}</option>
          {/each}
        </select>
      </div>
      {#if !geminiKeyConfigured}
        <p class="muted sidebar-card-note">
          Ohne Gemini API-Key bekommt jeder neue Eintrag den Standardnamen.
        </p>
      {/if}
    </div>
  </details>
</aside>
