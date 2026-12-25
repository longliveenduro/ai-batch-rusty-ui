<script lang="ts">
  import { isClaudeContainerUploadFile, type ProviderSpec } from './api';

  let {
    currentProvider,
    selectedFiles = [],
    enablePromptCache = $bindable(false),
    enableCodeExecution = $bindable(false),
  }: {
    currentProvider: ProviderSpec | null;
    selectedFiles?: string[];
    enablePromptCache: boolean;
    enableCodeExecution: boolean;
  } = $props();

  const hasPromptCache = $derived(Boolean(currentProvider?.supports_prompt_cache));
  const hasCodeExecution = $derived(
    Boolean(currentProvider?.supports_code_execution && currentProvider.code_execution_label),
  );
  const codeExecutionHint = $derived(currentProvider?.code_execution_hint ?? null);
  const codeExecutionCostHint = $derived(currentProvider?.code_execution_cost_hint ?? null);
  const codeExecutionTooltip = $derived(
    [codeExecutionHint, codeExecutionCostHint].filter(Boolean).join('\n') || undefined,
  );
  const showCodeExecutionHint = $derived(
    hasCodeExecution && enableCodeExecution && Boolean(codeExecutionHint),
  );
  const showCodeExecutionCostHint = $derived(
    hasCodeExecution && enableCodeExecution && Boolean(codeExecutionCostHint),
  );
  const containerUploadCount = $derived(
    currentProvider?.provider === 'claude' && enableCodeExecution
      ? selectedFiles.filter(isClaudeContainerUploadFile).length
      : 0,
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
      <label class="checkbox-row" title={codeExecutionTooltip}>
        <input type="checkbox" bind:checked={enableCodeExecution} />
        <span>{currentProvider?.code_execution_label}</span>
      </label>
    {/if}

    {#if showCodeExecutionHint}
      <p class="muted options-hint options-toggle-hint">{codeExecutionHint}</p>
    {/if}

    {#if showCodeExecutionCostHint && containerUploadCount > 0}
      <div class="notice warn options-toggle-hint">
        <strong>{containerUploadCount} Analysedatei(en) für Sandbox-Upload erkannt:</strong>
        {codeExecutionCostHint}
      </div>
    {:else if showCodeExecutionCostHint}
      <p class="muted options-hint options-toggle-hint">{codeExecutionCostHint}</p>
    {/if}
  </div>
{/if}
