<script lang="ts">
  import { copyToClipboard } from './clipboard';
  import { renderMarkdown, type MermaidBlock } from './markdown';
  import { renderMermaidDiagram } from './mermaid';

  interface Props {
    markdown: string;
    streaming?: boolean;
  }

  let { markdown, streaming = false }: Props = $props();
  let container: HTMLDivElement | null = $state(null);
  let renderRun = 0;

  const instanceId = Math.random().toString(36).slice(2, 10);
  const rendered = $derived(renderMarkdown(markdown));

  async function flashButton(button: HTMLButtonElement, text: string) {
    const ok = await copyToClipboard(text);
    const original = button.textContent || 'Kopieren';
    button.textContent = ok ? 'Kopiert ✓' : 'Fehler';
    setTimeout(() => {
      button.textContent = original;
    }, 1600);
  }

  function showMermaidFallback(blockEl: HTMLElement) {
    const stage = blockEl.querySelector<HTMLElement>('.mermaid-stage');
    if (stage) {
      stage.innerHTML =
        '<p class="notice warn mermaid-error">Diagramm konnte nicht gerendert werden (Syntaxfehler). Quelltext wird als Rückfall angezeigt.</p>';
    }
    blockEl.dataset.error = 'true';
    delete blockEl.dataset.rendered;
  }

  async function hydrateSingleMermaid(
    root: HTMLDivElement,
    block: MermaidBlock,
    runId: number,
    isCancelled: () => boolean,
  ) {
    const blockEl = root.querySelector<HTMLElement>(`.mermaid-block[data-mermaid-index="${block.index}"]`);
    const stage = blockEl?.querySelector<HTMLElement>('.mermaid-stage');
    if (!blockEl || !stage) return;
    try {
      const svg = await renderMermaidDiagram(block.source, `mmd-${instanceId}-${runId}-${block.index}`);
      if (isCancelled()) return;
      stage.innerHTML = svg;
      blockEl.dataset.rendered = 'true';
      delete blockEl.dataset.error;
    } catch {
      if (!isCancelled()) showMermaidFallback(blockEl);
    }
  }

  $effect(() => {
    const blocks = rendered.mermaidBlocks;
    const root = container;
    if (streaming || !root || blocks.length === 0) return;

    const currentRun = ++renderRun;
    let cancelled = false;
    for (const block of blocks) {
      void hydrateSingleMermaid(root, block, currentRun, () => cancelled);
    }
    return () => {
      cancelled = true;
    };
  });

  function toggleMermaidSource(button: HTMLButtonElement) {
    const blockEl = button.closest<HTMLElement>('.mermaid-block');
    if (!blockEl) return;
    const showing = blockEl.dataset.showSource === 'true';
    blockEl.dataset.showSource = showing ? 'false' : 'true';
    button.textContent = showing ? 'Quelltext' : 'Diagramm';
  }

  async function handleCopyClick(button: HTMLButtonElement, selector: string, containerCls: string) {
    const text = button.closest(containerCls)?.querySelector(selector)?.textContent ?? '';
    if (text) await flashButton(button, text);
  }

  async function handleClick(event: MouseEvent) {
    const target = event.target as HTMLElement | null;
    if (!target) return;
    const copyCode = target.closest<HTMLButtonElement>('button[data-copy-code]');
    if (copyCode) return handleCopyClick(copyCode, 'pre code', '.code-box');
    const copyMermaid = target.closest<HTMLButtonElement>('button[data-copy-mermaid]');
    if (copyMermaid) return handleCopyClick(copyMermaid, '.mermaid-source code', '.mermaid-block');
    const toggle = target.closest<HTMLButtonElement>('button[data-toggle-mermaid]');
    if (toggle) toggleMermaidSource(toggle);
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="markdown-body" bind:this={container} onclick={handleClick}>
  <!-- eslint-disable-next-line svelte/no-at-html-tags -- HTML wird direkt zuvor mit DOMPurify.sanitize bereinigt -->
  {@html rendered.html}
</div>
