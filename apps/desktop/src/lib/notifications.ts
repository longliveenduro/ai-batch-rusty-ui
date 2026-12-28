import { isTauriRuntime, type ExecutionMode, type JobEvent } from './api';
import type { SettingsNotice } from './jobState';
import type { JobStatus } from './status';

export const NOTIFICATION_STORAGE_KEY = 'aibui.notification_settings.v1';

export interface NotificationSettings {
  enabled: boolean;
}

export interface JobFinishedNotification {
  title: string;
  body: string;
  extra: { jobName: string };
}

type DispatchResult = 'sent' | 'denied';

const MODE_PREFIX: Partial<Record<ExecutionMode, string>> = {
  batch: 'Batch',
  background: 'Hintergrund-Job',
};

const FINISHED_COPY: Partial<Record<JobStatus, { heading: string; verb: string }>> = {
  succeeded: { heading: 'abgeschlossen', verb: 'ist fertig' },
  failed: { heading: 'fehlgeschlagen', verb: 'ist fehlgeschlagen' },
  cancelled: { heading: 'abgebrochen', verb: 'wurde abgebrochen' },
  expired: { heading: 'abgelaufen', verb: 'ist abgelaufen' },
};

const TEST_NOTIFICATION = {
  title: 'AI Batch Rusty UI',
  body: 'Test-Benachrichtigung: Desktop-Benachrichtigungen sind aktiv.',
};

const TEST_RESULTS: Record<DispatchResult, SettingsNotice> = {
  sent: { kind: 'ok', text: 'Test-Benachrichtigung wurde an das System gesendet.' },
  denied: { kind: 'err', text: 'Benachrichtigungsberechtigung wurde vom System verweigert.' },
};

const UNAVAILABLE_NOTICE: SettingsNotice = {
  kind: 'err',
  text: 'Desktop-Benachrichtigungen sind nur in der installierten Desktop-App verfügbar.',
};

export function defaultNotificationSettings(): NotificationSettings {
  return { enabled: true };
}

/** Lädt die Benachrichtigungseinstellung robust aus `localStorage` (Standard: aktiviert). */
export function loadNotificationSettings(): NotificationSettings {
  try {
    const raw = globalThis.localStorage.getItem(NOTIFICATION_STORAGE_KEY);
    const parsed = JSON.parse(raw ?? '{}') as Record<string, unknown> | null;
    return { enabled: !parsed || parsed.enabled !== false };
  } catch {
    return defaultNotificationSettings();
  }
}

/** Speichert die Benachrichtigungseinstellung best-effort im WebView-`localStorage`. */
export function saveNotificationSettings(settings: NotificationSettings): void {
  try {
    globalThis.localStorage.setItem(NOTIFICATION_STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // Speicherlimit oder deaktivierter Speicher darf die UI nicht blockieren.
  }
}

/** Erzeugt Titel, Text und Job-Referenz für eine Abschluss-Benachrichtigung. */
export function buildJobFinishedNotification(
  event: Extract<JobEvent, { kind: 'finished' }>,
): JobFinishedNotification | null {
  const prefix = MODE_PREFIX[event.mode];
  const copy = FINISHED_COPY[event.status];
  if (!prefix || !copy) return null;
  const label = event.label.trim() || event.name;
  return {
    title: `${prefix} ${copy.heading}`,
    body: `„${label}“ ${copy.verb}.`,
    extra: { jobName: event.name },
  };
}

function trimmedString(value: unknown): string | null {
  return typeof value === 'string' ? value.trim() || null : null;
}

/** Liest den gespeicherten Job-Namen sicher aus einem `onAction`-Payload. */
export function extractNotificationJobName(action: unknown): string | null {
  try {
    const raw = (action as { notification: { extra: { jobName: unknown } } }).notification.extra
      .jobName;
    return trimmedString(raw);
  } catch {
    return null;
  }
}

async function dispatchNotification(payload: {
  title: string;
  body: string;
  extra?: Record<string, unknown>;
}): Promise<DispatchResult> {
  const plugin = await import('@tauri-apps/plugin-notification');
  const granted =
    (await plugin.isPermissionGranted()) || (await plugin.requestPermission()) === 'granted';
  if (!granted) return 'denied';
  plugin.sendNotification(payload);
  return 'sent';
}

/** Sendet eine Desktop-Benachrichtigung für einen beendeten Batch-/Hintergrund-Job (best-effort). */
export async function notifyJobFinished(
  event: Extract<JobEvent, { kind: 'finished' }>,
): Promise<boolean> {
  const payload = isTauriRuntime() ? buildJobFinishedNotification(event) : null;
  if (!payload) return false;
  try {
    return (await dispatchNotification(payload)) === 'sent';
  } catch {
    return false;
  }
}

function formatError(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** Löst eine Test-Benachrichtigung aus und liefert eine deutsche Rückmeldung für die Einstellungen. */
export async function sendTestNotification(): Promise<SettingsNotice> {
  if (!isTauriRuntime()) return UNAVAILABLE_NOTICE;
  try {
    return TEST_RESULTS[await dispatchNotification(TEST_NOTIFICATION)];
  } catch (err) {
    return {
      kind: 'err',
      text: `Test-Benachrichtigung fehlgeschlagen: ${formatError(err)}`,
    };
  }
}

/** Registriert den Klick-Handler für Desktop-Benachrichtigungen (inkl. Cleanup). */
export async function onNotificationClick(
  callback: (jobName: string | null) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  try {
    const { onAction } = await import('@tauri-apps/plugin-notification');
    const listener = await onAction((event) => callback(extractNotificationJobName(event)));
    return () => void listener.unregister();
  } catch {
    return () => {};
  }
}
