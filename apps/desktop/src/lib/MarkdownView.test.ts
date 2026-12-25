import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import MarkdownView from './MarkdownView.svelte';
import * as mermaidMod from './mermaid';

vi.mock('./mermaid', async (importOriginal) => {
  const actual = await importOriginal<typeof import('./mermaid')>();
  return {
    ...actual,
    renderMermaidDiagram: vi.fn(),
  };
});

const renderMermaidMock = vi.mocked(mermaidMod.renderMermaidDiagram);

describe('MarkdownView', () => {
  beforeEach(() => {
    renderMermaidMock.mockReset();
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: vi.fn().mockResolvedValue(undefined) },
    });
  });

  it('rendert GFM-Tabellen, Code-Boxen mit Kopieren-Button und bereinigt XSS', async () => {
    const user = userEvent.setup();
    const writeTextSpy = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
    const md = [
      '| Spalte A | Spalte B |',
      '|---|---|',
      '| 1 | 2 |',
      '',
      '```rust',
      'let answer = 42;',
      '```',
      '',
      '<script>alert(1)</script><img src="x" onerror="alert(2)">',
    ].join('\n');

    const { container } = render(MarkdownView, { markdown: md });
    expect(container.querySelector('table')).not.toBeNull();
    expect(container.querySelector('script')).toBeNull();
    expect(container.querySelector('img')?.hasAttribute('onerror')).toBe(false);

    const copyBtn = screen.getByRole('button', { name: 'Kopieren' });
    await user.click(copyBtn);
    expect(writeTextSpy).toHaveBeenCalledWith('let answer = 42;');
    expect(copyBtn).toHaveTextContent('Kopiert ✓');
  });

  it('rendert Mermaid-Diagramme, erlaubt Quelltext-Umschaltung und Kopieren', async () => {
    const user = userEvent.setup();
    const writeTextSpy = vi.spyOn(navigator.clipboard, 'writeText').mockResolvedValue(undefined);
    renderMermaidMock.mockResolvedValue('<svg data-test="mermaid-svg"><text>OK</text></svg>');

    const md = '```mermaid\nflowchart LR\n  A --> B\n```';
    const { container } = render(MarkdownView, { markdown: md });

    await waitFor(() => {
      expect(container.querySelector('.mermaid-block')).toHaveAttribute('data-rendered', 'true');
    });
    expect(container.querySelector('svg[data-test="mermaid-svg"]')).not.toBeNull();

    const toggleBtn = screen.getByRole('button', { name: 'Quelltext' });
    await user.click(toggleBtn);
    expect(container.querySelector('.mermaid-block')).toHaveAttribute('data-show-source', 'true');
    expect(toggleBtn).toHaveTextContent('Diagramm');

    await user.click(toggleBtn);
    expect(container.querySelector('.mermaid-block')).toHaveAttribute('data-show-source', 'false');

    const copyBtn = screen.getByRole('button', { name: 'Kopieren' });
    await user.click(copyBtn);
    expect(writeTextSpy).toHaveBeenCalledWith('flowchart LR\n  A --> B');
  });

  it('fällt bei Mermaid-Syntaxfehler auf Hinweis und Quelltext zurück', async () => {
    renderMermaidMock.mockRejectedValue(new Error('Syntaxfehler'));

    const md = '```mermaid\nflowchart INVALID\n```';
    const { container } = render(MarkdownView, { markdown: md });

    await waitFor(() => {
      expect(container.querySelector('.mermaid-block')).toHaveAttribute('data-error', 'true');
    });
    expect(screen.getByText(/Diagramm konnte nicht gerendert werden/i)).toBeInTheDocument();
    expect(container.querySelector('.mermaid-source code')?.textContent).toBe('flowchart INVALID');
  });

  it('bereinigt gefährliches SVG in sanitizeMermaidSvg', () => {
    const dirty =
      '<svg><script>alert(1)</script><foreignObject><div>x</div></foreignObject><text onload="bad()">Hi</text></svg>';
    const clean = mermaidMod.sanitizeMermaidSvg(dirty);
    expect(clean).not.toContain('<script');
    expect(clean).not.toContain('foreignObject');
    expect(clean).not.toContain('onload');
    expect(clean).toContain('Hi');
  });

  it('rendert KaTeX-Formeln und bewahrt Währungsbeträge', () => {
    const { container } = render(MarkdownView, {
      markdown: 'Formel $a^2 + b^2 = c^2$ und Preis $5 bis $10.',
    });
    expect(container.querySelector('.katex')).not.toBeNull();
    expect(container.textContent).toContain('$5 bis $10');
  });

  it('rendert ungeschlossene Code-Blöcke während streaming=true und verzögert Mermaid bis streaming=false', async () => {
    renderMermaidMock.mockResolvedValue('<svg data-test="delayed-mmd"><text>OK</text></svg>');
    const md = '```rust\nlet x = 1;\n```\n\n```mermaid\nflowchart LR\n  A --> B\n```';
    const { container, rerender } = render(MarkdownView, { markdown: md, streaming: true });

    expect(container.querySelector('.code-box code.language-rust')).not.toBeNull();
    expect(renderMermaidMock).not.toHaveBeenCalled();

    await rerender({ markdown: md, streaming: false });
    await waitFor(() => {
      expect(renderMermaidMock).toHaveBeenCalledTimes(1);
    });
    expect(container.querySelector('svg[data-test="delayed-mmd"]')).not.toBeNull();
  });
});
