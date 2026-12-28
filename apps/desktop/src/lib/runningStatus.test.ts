import { describe, expect, it } from 'vitest';
import {
  STALE_AFTER_MS,
  elapsedSince,
  expectedDurationHint,
  formatClockTime,
  formatElapsed,
  formatSecondsAgo,
  isCheckStale,
  providerStateLabel,
} from './runningStatus';

describe('providerStateLabel', () => {
  it('übersetzt bekannte Anbieter-Status unabhängig von Groß-/Kleinschreibung', () => {
    expect(providerStateLabel('JOB_STATE_PENDING')).toContain('Warteschlange');
    expect(providerStateLabel('JOB_STATE_RUNNING')).toContain('verarbeitet');
    expect(providerStateLabel(' in_progress ')).toContain('verarbeitet');
    expect(providerStateLabel('validating')).toContain('prüft');
    expect(providerStateLabel('finalizing')).toContain('Ergebnisse');
    expect(providerStateLabel('canceling')).toContain('Abbruch');
  });

  it('fällt bei null, leer und unbekannt auf den Standardtext zurück', () => {
    for (const value of [null, undefined, '', 'JOB_STATE_UNSPECIFIED', 'komisch']) {
      expect(providerStateLabel(value)).toBe('Status vom Anbieter noch nicht gemeldet');
    }
  });
});

describe('elapsedSince', () => {
  it('berechnet die Differenz und begrenzt sie auf mindestens 0', () => {
    const start = Date.parse('2026-12-28T20:00:00');
    expect(elapsedSince('2026-12-28T20:00:00', start + 5000)).toBe(5000);
    expect(elapsedSince('2026-12-28T20:00:00', start - 5000)).toBe(0);
  });

  it('liefert null für nicht parsebare Werte', () => {
    expect(elapsedSince('gestern', Date.now())).toBeNull();
  });
});

describe('Formatierung', () => {
  it('formatiert die Laufzeit', () => {
    expect(formatElapsed(0)).toBe('unter 1 Min.');
    expect(formatElapsed(59_999)).toBe('unter 1 Min.');
    expect(formatElapsed(5 * 60_000)).toBe('5 Min.');
    expect(formatElapsed(65 * 60_000)).toBe('1 Std. 5 Min.');
    expect(formatElapsed(120 * 60_000)).toBe('2 Std. 0 Min.');
  });

  it('formatiert „vor N s“ und die Uhrzeit', () => {
    expect(formatSecondsAgo(4400)).toBe('vor 4 s');
    expect(formatSecondsAgo(-10)).toBe('vor 0 s');
    expect(formatClockTime(Date.parse('2026-12-28T20:05:09'))).toMatch(/^\d{2}:\d{2}:\d{2}$/);
  });
});

describe('expectedDurationHint & isCheckStale', () => {
  it('liefert Hinweise je Anbieter/Betriebsart und leer für Unbekanntes', () => {
    expect(expectedDurationHint('gemini', 'batch')).toContain('24 Stunden');
    expect(expectedDurationHint('gemini', 'background')).toContain('Long Decode');
    expect(expectedDurationHint('openai', 'batch')).toContain('OpenAI');
    expect(expectedDurationHint('claude', 'batch')).toContain('Claude');
    expect(expectedDurationHint('claude', 'live_chat')).toBe('');
  });

  it('erkennt veraltete Prüfungen nur mit vorhandenem Zeitstempel', () => {
    expect(isCheckStale(undefined, 1_000_000)).toBe(false);
    expect(isCheckStale(1_000_000, 1_000_000 + STALE_AFTER_MS)).toBe(false);
    expect(isCheckStale(1_000_000, 1_000_000 + STALE_AFTER_MS + 1)).toBe(true);
  });
});
