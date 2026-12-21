import type { ExecutionMode, JobRow, ProviderId } from './api';

const INT_FORMATTER = new Intl.NumberFormat('de-DE');
const CREATED_TZ_FORMATTER = new Intl.DateTimeFormat('de-DE', {
  day: '2-digit',
  month: '2-digit',
  year: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
});

const PROVIDER_LABELS: Record<ProviderId, string> = {
  gemini: 'Gemini',
  openai: 'OpenAI',
  claude: 'Claude',
};

const MODE_LABELS: Record<ExecutionMode, string> = {
  batch: 'Batch',
  background: 'Hintergrund (Long Decode)',
  live_chat: 'Live-Chat',
};

const COST_MODE_PHRASES: Record<ExecutionMode, string> = {
  batch: 'als Batch',
  background: 'im Hintergrund-Modus (Standardpreis)',
  live_chat: 'im Live-Chat',
};

export interface TokenTotals {
  input: number;
  cached: number;
  tool: number;
  cachePercent: number | null;
}

export function providerLabel(provider: ProviderId): string {
  return PROVIDER_LABELS[provider] ?? provider;
}

export function modeLabel(mode: ExecutionMode, status?: string): string {
  if (status === 'legacy_sync') return 'Alt (synchron)';
  return MODE_LABELS[mode] ?? mode;
}

export function costModePhrase(mode: ExecutionMode, status?: string): string {
  if (status === 'legacy_sync') return 'zum Standardpreis (älterer synchroner Lauf)';
  return COST_MODE_PHRASES[mode] ?? mode;
}

export function formatUsd(raw: string | null | undefined): string {
  if (raw === null || raw === undefined) return '';
  const trimmed = raw.trim();
  if (!trimmed) return '';
  const num = Number(trimmed.replace(',', '.'));
  if (!Number.isFinite(num) || num < 0) return '';
  if (num > 0 && num < 0.0001) return '< 0,0001';
  const fixed = num.toFixed(4).replace(/0+$/, '');
  const parts = fixed.split('.');
  const frac = parts[1] ?? '';
  const normalized = frac.length < 2 ? num.toFixed(2) : fixed.replace(/\.$/, '');
  return normalized.replace('.', ',');
}

export function formatInteger(value: number): string {
  return INT_FORMATTER.format(value);
}

export function formatCreated(created: string): string {
  const trimmed = created.trim();
  if (!trimmed) return 'unbekannt';
  if (/(?:Z|[+-]\d{2}:?\d{2})$/i.test(trimmed)) {
    const parsed = new Date(trimmed);
    if (!Number.isNaN(parsed.getTime())) {
      return CREATED_TZ_FORMATTER.format(parsed);
    }
    return trimmed;
  }
  const match = trimmed.match(/^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?/);
  if (!match) return trimmed;
  const [, year, month, day, hour, minute] = match;
  if (hour !== undefined && minute !== undefined) {
    return `${day}.${month}.${year}, ${hour}:${minute}`;
  }
  return `${day}.${month}.${year}`;
}

export function formatDuration(secs: number): string {
  return `${formatInteger(secs)} s`;
}

export function formatSize(bytes: number | null): string {
  if (bytes === null) return '';
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

export function summarizeRowTokens(rows: JobRow[]): TokenTotals {
  let input = 0;
  let cached = 0;
  let tool = 0;
  for (const row of rows) {
    input += row.usage.input;
    cached += row.usage.cached;
    tool += row.usage.tool;
  }
  const cachePercent = input > 0 ? Math.round((cached / input) * 100) : null;
  return { input, cached, tool, cachePercent };
}
