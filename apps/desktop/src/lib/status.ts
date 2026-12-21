export type JobStatus =
  | 'submitting'
  | 'running'
  | 'succeeded'
  | 'failed'
  | 'cancelled'
  | 'expired'
  | 'legacy_sync'
  | 'unknown';

export type BadgeTone = 'ok' | 'warn' | 'err' | 'accent';

const STATUS_META: Record<JobStatus, { label: string; tone: BadgeTone }> = {
  submitting: { label: 'Wird gestartet', tone: 'accent' },
  running: { label: 'Läuft', tone: 'accent' },
  succeeded: { label: 'Fertig', tone: 'ok' },
  failed: { label: 'Fehlgeschlagen', tone: 'err' },
  cancelled: { label: 'Abgebrochen', tone: 'warn' },
  expired: { label: 'Abgelaufen', tone: 'warn' },
  legacy_sync: { label: 'Alt (synchron)', tone: 'warn' },
  unknown: { label: 'Unbekannt', tone: 'warn' },
};

export function statusLabel(status: string): string {
  return STATUS_META[status as JobStatus]?.label ?? status;
}

export function statusTone(status: string): BadgeTone {
  return STATUS_META[status as JobStatus]?.tone ?? 'warn';
}

export function basenameOf(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

function extractObjectErrorMessage(error: object): string | null {
  if (!('message' in error)) return null;
  const msg = (error as { message?: unknown }).message;
  return typeof msg === 'string' && msg.trim() ? msg : null;
}

export function formatJobError(error: unknown): string {
  if (!error) return '';
  if (typeof error === 'string') return error;
  if (typeof error === 'object') {
    const message = extractObjectErrorMessage(error);
    if (message) return message;
  }
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}
