import { describe, expect, it } from 'vitest';
import { renderMermaidDiagram, sanitizeMermaidSvg } from './mermaid';

describe('mermaid (v13)', () => {
  it('rendert Flowcharts als bereinigtes SVG mit <text> und ohne <foreignObject> oder <script>', async () => {
    const svg = await renderMermaidDiagram('flowchart LR\n  A[Start] --> B[Ende]', 'mmd-v13-valid');
    expect(svg).toContain('<svg');
    expect(svg).toContain('<text');
    expect(svg).toContain('Start');
    expect(svg).toContain('Ende');
    expect(svg).not.toMatch(/<foreignObject\b/i);
    expect(svg).not.toMatch(/<script\b/i);
  });

  it('weist fehlerhafte Diagramme ab und hinterlässt keinen Fehlerknoten im DOM', async () => {
    await expect(
      renderMermaidDiagram('flowchart INVALID\n  A ---> ???', 'mmd-v13-invalid'),
    ).rejects.toThrow();
    expect(document.getElementById('dmmd-v13-invalid')).toBeNull();
  });

  it('entfernt gefährliche Tags und Event-Handler in sanitizeMermaidSvg', () => {
    const dirty =
      '<svg><script>alert(1)</script><foreignObject><div>x</div></foreignObject><iframe src="x"></iframe><text onload="bad()">OK</text></svg>';
    const clean = sanitizeMermaidSvg(dirty);
    expect(clean).toContain('<svg');
    expect(clean).toContain('<text');
    expect(clean).toContain('OK');
    expect(clean).not.toMatch(/<script\b/i);
    expect(clean).not.toMatch(/<foreignObject\b/i);
    expect(clean).not.toMatch(/<iframe\b/i);
    expect(clean).not.toMatch(/\bonload=/i);
  });
});
