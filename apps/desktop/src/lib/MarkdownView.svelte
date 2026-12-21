<script lang="ts">
  import DOMPurify from 'dompurify';
  import hljs from 'highlight.js';
  import { Marked } from 'marked';

  interface Props {
    markdown: string;
  }

  let { markdown }: Props = $props();

  function escapeHtml(raw: string): string {
    return raw
      .replaceAll('&', '&amp;')
      .replaceAll('<', '&lt;')
      .replaceAll('>', '&gt;')
      .replaceAll('"', '&quot;')
      .replaceAll("'", '&#39;');
  }

  function highlightCode(text: string, lang: string | undefined): {
    label: string;
    langClass: string;
    highlighted: string;
  } {
    const cleanLang = (lang || '').trim().split(/\s+/)[0] || '';
    const hasLang = Boolean(cleanLang && hljs.getLanguage(cleanLang));
    return {
      label: escapeHtml(cleanLang || 'text'),
      langClass: hasLang ? `language-${escapeHtml(cleanLang)}` : 'language-plaintext',
      highlighted: hasLang ? hljs.highlight(text, { language: cleanLang }).value : escapeHtml(text),
    };
  }

  const marked = new Marked({
    gfm: true,
    breaks: false,
    renderer: {
      code({ text, lang }) {
        const { label, langClass, highlighted } = highlightCode(text, lang);
        return (
          `<div class="code-box">` +
          `<div class="code-header">` +
          `<span class="code-lang">${label}</span>` +
          `<button type="button" class="copy-btn" data-copy-code="true">Kopieren</button>` +
          `</div>` +
          `<pre><code class="hljs ${langClass}">${highlighted}</code></pre>` +
          `</div>`
        );
      },
    },
  });

  const renderedHtml = $derived.by(() => {
    const rawHtml = marked.parse(markdown) as string;
    return DOMPurify.sanitize(rawHtml, {
      ADD_ATTR: ['data-copy-code', 'type'],
    });
  });

  async function copyCodeFromButton(button: HTMLButtonElement) {
    const codeText = button.closest('.code-box')?.querySelector('pre code')?.textContent ?? '';
    if (!codeText) return;

    try {
      await navigator.clipboard.writeText(codeText);
      const original = button.textContent || 'Kopieren';
      button.textContent = 'Kopiert ✓';
      setTimeout(() => {
        button.textContent = original;
      }, 1600);
    } catch {
      button.textContent = 'Fehler';
    }
  }

  async function handleClick(event: MouseEvent) {
    const target = event.target as HTMLElement | null;
    const button = target?.closest<HTMLButtonElement>('button[data-copy-code]');
    if (button) {
      await copyCodeFromButton(button);
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="markdown-body" onclick={handleClick}>
  <!-- eslint-disable-next-line svelte/no-at-html-tags -- HTML wird direkt zuvor mit DOMPurify.sanitize bereinigt -->
  {@html renderedHtml}
</div>
