<script lang="ts">
  import type { ProviderSpec } from './api';

  let {
    currentProvider,
    enablePromptCache = $bindable(false),
    enableCodeExecution = $bindable(false),
  }: {
    currentProvider: ProviderSpec | null;
    enablePromptCache: boolean;
    enableCodeExecution: boolean;
  } = $props();

  const hasPromptCache = $derived(Boolean(currentProvider?.supports_prompt_cache));
  const hasCodeExecution = $derived(
    Boolean(currentProvider?.supports_code_execution && currentProvider.code_execution_label),
  );
  const hasFeatureToggles = $derived(hasPromptCache || hasCodeExecution);
</script>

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
