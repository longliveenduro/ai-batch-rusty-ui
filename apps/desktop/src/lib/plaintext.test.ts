import { describe, expect, it } from 'vitest';
import { markdownToPlainText } from './plaintext';

describe('markdownToPlainText', () => {
  it('entfernt Markdown-Syntax und erhält Absätze, Überschriften und Zeilenumbrüche', () => {
    const md = '# Titel\n\nHallo **Welt** und *Rust* sowie `code` und ~~alt~~.\nZweite Zeile.\n\n---';
    expect(markdownToPlainText(md)).toBe(
      'Titel\n\nHallo Welt und Rust sowie code und alt. Zweite Zeile.',
    );
  });

  it('formatiert Aufzählungen, nummerierte Listen, Unterpunkte und lockere Listen', () => {
    const nested = '- Eins\n  - Unterpunkt\n- Zwei';
    expect(markdownToPlainText(nested)).toBe('• Eins\n  • Unterpunkt\n• Zwei');

    const ordered = '3. Drei\n4. Vier';
    expect(markdownToPlainText(ordered)).toBe('3. Drei\n4. Vier');

    const loose = '- Alpha\n\n- Beta';
    expect(markdownToPlainText(loose)).toBe('• Alpha\n\n• Beta');
  });

  it('trennt GFM-Tabellenzellen durch Tabulatoren und entfernt Code-Fences', () => {
    const md = [
      '| Name | Wert |',
      '|---|---|',
      '| **A** | `1` |',
      '| B | 2 |',
      '',
      '```rust',
      'fn main() {}',
      '```',
      '',
      '```mermaid',
      'flowchart LR',
      '  A --> B',
      '```',
    ].join('\n');

    expect(markdownToPlainText(md)).toBe(
      'Name\tWert\nA\t1\nB\t2\n\nfn main() {}\n\nflowchart LR\n  A --> B',
    );
  });

  it('formatiert Links, Mail-/Tel-Adressen, Bilder, Blockquotes und HTML', () => {
    const md = [
      '> Zitat **wichtig**',
      '',
      '[Doku](https://example.org/docs) · [https://example.org](https://example.org/) · [Mail](mailto:a@b.de) · [Tel](tel:+49123)',
      '',
      '![Diagramm Alt](bild.png)',
      '',
      'Zeile A<br>Zeile B <span>Text</span>',
    ].join('\n');

    const plain = markdownToPlainText(md);
    expect(plain).toContain('Zitat wichtig');
    expect(plain).toContain('Doku (https://example.org/docs)');
    expect(plain).toContain('https://example.org');
    expect(plain).not.toContain('https://example.org (');
    expect(plain).toContain('Mail (a@b.de)');
    expect(plain).toContain('Tel (+49123)');
    expect(plain).toContain('Diagramm Alt');
    expect(plain).toContain('Zeile A\nZeile B Text');
  });

  it('bewahrt LaTeX-Formeln und normale Währungsbeträge unverändert', () => {
    const md = 'Formel **$E = mc^2$**, Block:\n\n$$\\frac{a}{b}$$\n\nPreis: $5 bis $10.';
    const plain = markdownToPlainText(md);
    expect(plain).toContain('$E = mc^2$');
    expect(plain).toContain('$$\\frac{a}{b}$$');
    expect(plain).toContain('$5 bis $10');
  });
});
