import type { ExecutionMode, ProviderId } from './api';

/** Abstand der automatischen Statusabfragen (spiegelt `POLL_INTERVAL` in `aibui-core`). */
export const POLL_INTERVAL_SECONDS = 10;

/** Nach dieser Zeit ohne erfolgreiche Abfrage warnt die Oberfläche. */
export const STALE_AFTER_MS = 60_000;

const MS_PER_MINUTE = 60_000;
const MINUTES_PER_HOUR = 60;

const UNKNOWN_STATE_LABEL = 'Status vom Anbieter noch nicht gemeldet';

const PROVIDER_STATE_LABELS: Record<string, string> = {
  job_state_pending: 'Wartet beim Anbieter in der Warteschlange',
  job_state_queued: 'Wartet beim Anbieter in der Warteschlange',
  queued: 'Wartet beim Anbieter in der Warteschlange',
  job_state_running: 'Wird beim Anbieter verarbeitet',
  in_progress: 'Wird beim Anbieter verarbeitet',
  validating: 'Anbieter prüft die Eingaben',
  finalizing: 'Anbieter stellt die Ergebnisse bereit',
  canceling: 'Abbruch wird beim Anbieter ausgeführt',
  cancelling: 'Abbruch wird beim Anbieter ausgeführt',
  job_state_unspecified: UNKNOWN_STATE_LABEL,
};

const EXPECTED_DURATION_HINTS: Record<string, string> = {
  'gemini:batch':
    'Gemini verarbeitet Batches asynchron (50 % Rabatt): Viele Jobs sind nach wenigen Minuten fertig, das Zielfenster des Anbieters beträgt aber bis zu 24 Stunden. Eine lange Laufzeit ist daher normal und kein Fehler – Fehler würden hier direkt als Abruffehler oder Status „Fehlgeschlagen“ angezeigt.',
  'gemini:background':
    'Hintergrund-Läufe (Long Decode) können je nach Denktiefe und Ausgabelänge mehrere Minuten dauern.',
  'openai:batch':
    'OpenAI schließt Batches innerhalb des 24-Stunden-Fensters ab, oft deutlich schneller.',
  'claude:batch':
    'Claude-Batches sind meist innerhalb einer Stunde fertig, spätestens nach 24 Stunden.',
};

const CLOCK_FORMATTER = new Intl.DateTimeFormat('de-DE', {
  hour: '2-digit',
  minute: '2-digit',
  second: '2-digit',
});

/** Verständliche deutsche Beschreibung des rohen Anbieter-Status. */
export function providerStateLabel(state: string | null | undefined): string {
  return PROVIDER_STATE_LABELS[String(state).trim().toLowerCase()] ?? UNKNOWN_STATE_LABEL;
}

/** Millisekunden seit `created` (lokale Zeit) oder `null`, wenn nicht parsebar. */
export function elapsedSince(created: string, now: number): number | null {
  const start = Date.parse(created);
  return Number.isNaN(start) ? null : Math.max(0, now - start);
}

/** Laufzeit als „unter 1 Min.“, „Y Min.“ oder „X Std. Y Min.“. */
export function formatElapsed(ms: number): string {
  const minutes = Math.floor(ms / MS_PER_MINUTE);
  if (minutes < 1) return 'unter 1 Min.';
  const hours = Math.floor(minutes / MINUTES_PER_HOUR);
  const rest = minutes % MINUTES_PER_HOUR;
  return hours > 0 ? `${hours} Std. ${rest} Min.` : `${rest} Min.`;
}

/** „vor N s“ für einen Abstand in Millisekunden. */
export function formatSecondsAgo(ms: number): string {
  return `vor ${Math.max(0, Math.round(ms / 1000))} s`;
}

export function formatClockTime(ms: number): string {
  return CLOCK_FORMATTER.format(new Date(ms));
}

/** Hinweis zur erwarteten Dauer je Anbieter und Betriebsart (leer, wenn unbekannt). */
export function expectedDurationHint(provider: ProviderId, mode: ExecutionMode): string {
  return EXPECTED_DURATION_HINTS[`${provider}:${mode}`] ?? '';
}

export function isCheckStale(lastCheckedAt: number | undefined, now: number): boolean {
  return lastCheckedAt !== undefined && now - lastCheckedAt > STALE_AFTER_MS;
}
