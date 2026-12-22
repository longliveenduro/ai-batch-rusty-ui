import { describe, expect, it } from 'vitest';
import {
  isLikelyCurrencyContent,
  protectMathExpressions,
  renderKatex,
  restoreMathExpressions,
} from './math';
import { renderMarkdown } from './markdown';

describe('math – KaTeX & Währungsschutz', () => {
  it('erkennt typische Währungsausdrücke und lässt echte Formeln passieren', () => {
    expect(isLikelyCurrencyContent('100')).toBe(true);
    expect(isLikelyCurrencyContent('20.000')).toBe(true);
    expect(isLikelyCurrencyContent('19,99')).toBe(true);
    expect(isLikelyCurrencyContent('100 und 200')).toBe(true);
    expect(isLikelyCurrencyContent('   ')).toBe(true);

    expect(isLikelyCurrencyContent('E = mc^2')).toBe(false);
    expect(isLikelyCurrencyContent('2x + 1')).toBe(false);
    expect(isLikelyCurrencyContent('1 + 2 = 3')).toBe(false);
    expect(isLikelyCurrencyContent('5\\,\\%')).toBe(false);
    expect(isLikelyCurrencyContent('n')).toBe(false);
    expect(isLikelyCurrencyContent('\\alpha + \\beta')).toBe(false);
  });

  it('rendert Inline- und Block-Formeln mit KaTeX und schützt Währungsbeträge', () => {
    const md = [
      'Inline: $E = mc^2$ und $a + b = c$.',
      '',
      'Beträge: $5 bis $10, $20.000 und $30.000, $100 und 200$, $10$ und $20$.',
      '',
      '$$',
      '\\sum_{i=1}^{n} x_i = \\frac{n(n+1)}{2}',
      '$$',
      '',
      'Code: `$x + y$` und',
      '```bash',
      'echo "$HOME" && echo "$$PID$$"',
      '```',
    ].join('\n');

    const { html } = renderMarkdown(md);
    const container = document.createElement('div');
    container.innerHTML = html;

    // KaTeX-Ausgabe für Inline- und Display-Formeln
    expect(container.querySelectorAll('.katex').length).toBeGreaterThanOrEqual(3);
    expect(container.querySelectorAll('.katex-block .katex-display')).toHaveLength(1);

    // Währungsbeträge bleiben unverändert als normaler Text erhalten
    const paragraphs = Array.from(container.querySelectorAll('p')).map((p) => p.textContent ?? '');
    const currencyLine = paragraphs.find((p) => p.startsWith('Beträge:')) ?? '';
    expect(currencyLine).toContain('$5 bis $10');
    expect(currencyLine).toContain('$20.000 und $30.000');
    expect(currencyLine).toContain('$100 und 200$');
    expect(currencyLine).toContain('$10$ und $20$');

    // Code-Spans und Code-Blöcke werden niemals als Formel interpretiert
    expect(container.querySelector('p code')?.textContent).toBe('$x + y$');
    expect(container.querySelector('pre code')?.textContent).toContain('$HOME');
    expect(container.querySelector('pre code')?.textContent).toContain('$$PID$$');
  });

  it('sichert trust: false gegen gefährliche KaTeX-Befehle ab', () => {
    const html = renderKatex('\\href{javascript:alert(1)}{Klick}', false);
    const el = document.createElement('div');
    el.innerHTML = html;
    expect(el.querySelector('a')).toBeNull();
    expect(html).not.toContain('href="javascript:');
  });

  it('schützt und stellt Formeln für die Klartext-Kopie unverändert wieder her', () => {
    const input = 'Formel $x^2 + 1$ und Block $$\\frac{1}{2}$$ sowie Preis $5 bis $10.';
    const protectedResult = protectMathExpressions(input);
    expect(protectedResult.formulas).toEqual(['$x^2 + 1$', '$$\\frac{1}{2}$$']);
    expect(protectedResult.text).toContain('$5 bis $10');
    expect(restoreMathExpressions(protectedResult.text, protectedResult.formulas)).toBe(input);

    // Wenn die Platzhalterzeichen bereits vorkommen, bleibt der Text unangetastet
    const collision = '\ue0000\ue001 $x = 1$';
    const untouched = protectMathExpressions(collision);
    expect(untouched.formulas).toEqual([]);
    expect(untouched.text).toBe(collision);
  });
});
