<script lang="ts">
  import type { ExecutionMode, ModelItem, ProviderSpec } from './api';

  let {
    currentProvider,
    currentModel,
    selectedMode,
    effortsAsOf,
    providerDisplayName,
    nameFieldPlaceholder,
    nameSourceChars,
    showCrossProviderHint,
    selectedEffort = $bindable(),
    maxOutputTokens = $bindable(),
    jobLabel = $bindable(),
    enablePromptCache = $bindable(),
    enableCodeExecution = $bindable(),
  }: {
    currentProvider: ProviderSpec | null;
    currentModel: ModelItem | null;
    selectedMode: ExecutionMode;
    effortsAsOf: string;
    providerDisplayName: string;
    nameFieldPlaceholder: string;
    nameSourceChars: number;
    showCrossProviderHint: boolean;
    selectedEffort: string;
    maxOutputTokens: number;
    jobLabel: string;
    enablePromptCache: boolean;
    enableCodeExecution: boolean;
  } = $props();

  const hasCustomEffort = $derived(
    selectedEffort !== 'Standard' && !(currentModel?.efforts ?? []).includes(selectedEffort),
  );
  const maxOutputLimit = $derived(
    selectedMode === 'background'
      ? currentProvider?.max_output_tokens_background
      : currentProvider?.max_output_tokens_batch,
  );
  const hasPromptCache = $derived(Boolean(currentProvider?.supports_prompt_cache));
  const hasCodeExecution = $derived(
    Boolean(currentProvider?.supports_code_execution && currentProvider.code_execution_label),
  );
  const hasFeatureToggles = $derived(hasPromptCache || hasCodeExecution);
</script>

<div class="composer-options">
  <div class="grid-3">
    <div class="field">
      <label for="effort-select">Denktiefe (Stand {effortsAsOf})</label>
      <select id="effort-select" bind:value={selectedEffort}>
        <option value="Standard">Standard (Anbieter-Vorgabe)</option>
        {#each currentModel?.efforts ?? [] as level (level)}
          <option value={level}>{level}</option>
        {/each}
        {#if hasCustomEffort}
          <option value={selectedEffort}>{selectedEffort}</option>
        {/if}
      </select>
    </div>

    <div class="field">
      <label for="max-out-input">
        Max. Ausgabe-Token (Limit: {maxOutputLimit})
      </label>
      <input id="max-out-input" type="number" min="256" step="256" bind:value={maxOutputTokens} />
    </div>

    <div class="field">
      <label for="job-label-input">Name (optional)</label>
      <input
        id="job-label-input"
        type="text"
        placeholder={nameFieldPlaceholder}
        bind:value={jobLabel}
      />
    </div>
  </div>

  {#if showCrossProviderHint}
    <p class="muted options-hint">
      Der Name wird mit Gemini erzeugt: Ein Auszug der Prompts (höchstens {nameSourceChars}
      Zeichen, ohne Dateien) geht dafür an Google, auch bei einem
      {providerDisplayName}-Lauf. Abschalten: Seitenleiste, „Namen der Einträge“.
    </p>
  {/if}

  {#if hasFeatureToggles}
    <div class="options-toggles">
      {#if hasPromptCache}
        <label class="checkbox-row">
          <input type="checkbox" bind:checked={enablePromptCache} />
          <span>Dateien im Prompt-Cache halten (1 Stunde, Schreiben 2× Eingabepreis)</span>
        </label>
      {/if}

      {#if hasCodeExecution}
        <label class="checkbox-row">
          <input type="checkbox" bind:checked={enableCodeExecution} />
          <span>{currentProvider?.code_execution_label}</span>
        </label>
      {/if}
    </div>
  {/if}
</div>
