import DOMPurify from 'dompurify';
import type { RowFile } from './api';

export type ArtifactKind = 'image' | 'pdf' | 'office' | 'other';

const EXTENSION_META: Readonly<Record<string, { kind: ArtifactKind; label: string }>> = {
  '.png': { kind: 'image', label: 'Bild' },
  '.jpg': { kind: 'image', label: 'Bild' },
  '.jpeg': { kind: 'image', label: 'Bild' },
  '.webp': { kind: 'image', label: 'Bild' },
  '.gif': { kind: 'image', label: 'Bild' },
  '.svg': { kind: 'image', label: 'SVG' },
  '.pdf': { kind: 'pdf', label: 'PDF' },
  '.docx': { kind: 'office', label: 'Word' },
  '.xlsx': { kind: 'office', label: 'Excel' },
  '.pptx': { kind: 'office', label: 'PowerPoint' },
};

function fileExtension(name: string): string {
  const trimmed = name.trim();
  const dot = trimmed.lastIndexOf('.');
  return dot > 0 ? trimmed.slice(dot).toLowerCase() : '';
}

export function artifactDisplayName(file: RowFile): string {
  return file.name || file.id;
}

export function classifyArtifact(file: RowFile): ArtifactKind {
  const ext = fileExtension(artifactDisplayName(file));
  return EXTENSION_META[ext]?.kind ?? 'other';
}

export function artifactTypeLabel(file: RowFile): string {
  const ext = fileExtension(artifactDisplayName(file));
  return EXTENSION_META[ext]?.label ?? 'Datei';
}

export function exportFileName(fileStem: string): string {
  const trimmed = fileStem.trim();
  return `${trimmed || 'ergebnisse'}.md`;
}

export function base64ToBytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function sanitizeSvgBytes(bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  const raw = new TextDecoder('utf-8').decode(bytes);
  const clean = DOMPurify.sanitize(raw, {
    USE_PROFILES: { svg: true, svgFilters: true },
    FORBID_TAGS: ['script', 'foreignObject', 'iframe', 'object', 'embed'],
  });
  return new TextEncoder().encode(clean) as Uint8Array<ArrayBuffer>;
}

export function createPreviewBlobUrl(base64: string, mimeType: string): string {
  const bytes = base64ToBytes(base64);
  const safeBytes =
    mimeType === 'image/svg+xml'
      ? sanitizeSvgBytes(bytes)
      : (new Uint8Array(bytes) as Uint8Array<ArrayBuffer>);
  const blob = new Blob([safeBytes], { type: mimeType });
  return URL.createObjectURL(blob);
}
