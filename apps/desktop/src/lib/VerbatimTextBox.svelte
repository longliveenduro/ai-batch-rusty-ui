<script lang="ts">
  import { copyToClipboard } from './clipboard';

  let {
    text,
    label = '',
    copyAriaLabel = 'Text kopieren',
  }: {
    text: string;
    label?: string;
    copyAriaLabel?: string;
  } = $props();

  let copyLabel = $state('Kopieren');
  let resetTimer: ReturnType<typeof setTimeout> | undefined;

  function clearResetTimer() {
    if (resetTimer !== undefined) {
      clearTimeout(resetTimer);
      resetTimer = undefined;
    }
  }

  $effect(() => clearResetTimer);

  async function onCopy() {
    clearResetTimer();
    const ok = await copyToClipboard(text);
    copyLabel = ok ? 'Kopiert ✓' : 'Fehler';
    resetTimer = setTimeout(() => {
      copyLabel = 'Kopieren';
      resetTimer = undefined;
    }, 1600);
  }
</script>

<div class="verbatim-box">
  <div class="verbatim-header">
    <span class="verbatim-label">{label}</span>
    <button type="button" class="copy-btn" aria-label={copyAriaLabel} onclick={onCopy}>
      {copyLabel}
    </button>
  </div>
  <pre class="verbatim-pre">{text}</pre>
</div>
