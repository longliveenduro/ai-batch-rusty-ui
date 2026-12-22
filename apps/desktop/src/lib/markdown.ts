import DOMPurify from 'dompurify';
import hljs from 'highlight.js';
import { Marked } from 'marked';
import { createMathExtensions } from './math';

export interface MermaidBlock {
  index: number;
  source: string;
}

export interface RenderedMarkdown {
  html: string;
  mermaidBlocks: MermaidBlock[];
}

const SANITIZE_CONFIG = {
  USE_PROFILES: { html: true, svg: true, mathMl: true },
  ADD_ATTR: [
    'data-copy-code',
    'data-copy-mermaid',
    'data-toggle-mermaid',
    'data-mermaid-index',
    'aria-hidden',
    'type',
  ],
  FORBID_TAGS: ['script', 'iframe', 'object', 'embed', 'form'],
  FORBID_ATTR: ['onerror', 'onload', 'onclick'],
};

export function escapeHtml(raw: string): string {
  return raw
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

function normalizeCodeLang(lang: string | undefined): string {
  return (lang || '').trim().split(/\s+/)[0] || '';
}

function highlightCode(
  text: string,
  lang: string | undefined,
): { label: string; langClass: string; highlighted: string } {
  const cleanLang = normalizeCodeLang(lang);
  const hasLang = Boolean(cleanLang && hljs.getLanguage(cleanLang));
  return {
    label: escapeHtml(cleanLang || 'text'),
    langClass: hasLang ? `language-${escapeHtml(cleanLang)}` : 'language-plaintext',
    highlighted: hasLang ? hljs.highlight(text, { language: cleanLang }).value : escapeHtml(text),
  };
}

function renderCodeBox(text: string, lang: string | undefined): string {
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
}

function renderMermaidBox(source: string, index: number): string {
  const escaped = escapeHtml(source);
  return (
    `<div class="mermaid-block" data-mermaid-index="${index}">` +
    `<div class="code-header">` +
    `<span class="code-lang">mermaid</span>` +
    `<div class="mermaid-actions">` +
    `<button type="button" class="copy-btn" data-toggle-mermaid="true">Quelltext</button>` +
    `<button type="button" class="copy-btn" data-copy-mermaid="true">Kopieren</button>` +
    `</div>` +
    `</div>` +
    `<div class="mermaid-stage"><p class="muted mermaid-loading">Diagramm wird gerendert …</p></div>` +
    `<pre class="mermaid-source"><code class="language-mermaid">${escaped}</code></pre>` +
    `</div>`
  );
}

export function renderMarkdown(markdown: string): RenderedMarkdown {
  const mermaidBlocks: MermaidBlock[] = [];
  const marked = new Marked({
    gfm: true,
    breaks: false,
    renderer: {
      code({ text, lang }) {
        if (normalizeCodeLang(lang).toLowerCase() === 'mermaid') {
          const index = mermaidBlocks.length;
          mermaidBlocks.push({ index, source: text });
          return renderMermaidBox(text, index);
        }
        return renderCodeBox(text, lang);
      },
    },
  });
  marked.use({ extensions: createMathExtensions() });

  const rawHtml = marked.parse(markdown) as string;
  return {
    html: DOMPurify.sanitize(rawHtml, SANITIZE_CONFIG),
    mermaidBlocks,
  };
}
