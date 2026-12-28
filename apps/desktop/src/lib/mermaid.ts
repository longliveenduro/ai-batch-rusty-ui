import DOMPurify from 'dompurify';

type MermaidApi = typeof import('mermaid').default;

let mermaidPromise: Promise<MermaidApi> | null = null;

export function sanitizeMermaidSvg(svg: string): string {
  return DOMPurify.sanitize(svg, {
    USE_PROFILES: { svg: true, svgFilters: true },
    FORBID_TAGS: ['script', 'foreignObject', 'iframe', 'object', 'embed'],
  });
}

async function getMermaid(): Promise<MermaidApi> {
  if (!mermaidPromise) {
    mermaidPromise = import('mermaid').then((mod) => {
      const api = mod.default;
      // Mermaid v13 rendert Labels im Kern ausschließlich als SVG-<text> (ohne <foreignObject>);
      // `flowchart.htmlLabels` wurde daher in v13 entfernt.
      api.initialize({
        startOnLoad: false,
        securityLevel: 'strict',
        theme: 'dark',
        suppressErrorRendering: true,
      });
      return api;
    });
  }
  return mermaidPromise;
}

function removeStrayErrorNode(renderId: string): void {
  document.getElementById(`d${renderId}`)?.remove();
}

export async function renderMermaidDiagram(source: string, renderId: string): Promise<string> {
  const api = await getMermaid();
  try {
    const result = await api.render(renderId, source);
    return sanitizeMermaidSvg(result.svg);
  } catch (err) {
    removeStrayErrorNode(renderId);
    throw err;
  }
}
