import { describe, expect, it } from 'vitest';
import { basenameOf, formatJobError, statusLabel, statusTone, type BadgeTone, type JobStatus } from './status';

describe('status', () => {
  it.each<[JobStatus, string, BadgeTone]>([
    ['submitting', 'Wird gestartet', 'accent'],
    ['running', 'Läuft', 'accent'],
    ['succeeded', 'Fertig', 'ok'],
    ['failed', 'Fehlgeschlagen', 'err'],
    ['cancelled', 'Abgebrochen', 'warn'],
    ['expired', 'Abgelaufen', 'warn'],
    ['legacy_sync', 'Alt (synchron)', 'warn'],
    ['unknown', 'Unbekannt', 'warn'],
  ])('liefert deutsches Label und Tone für Status %s', (status, label, tone) => {
    expect(statusLabel(status)).toBe(label);
    expect(statusTone(status)).toBe(tone);
  });

  it('fällt bei unbekanntem Status-String auf Rohwert bzw. warn zurück', () => {
    expect(statusLabel('custom_state')).toBe('custom_state');
    expect(statusTone('custom_state')).toBe('warn');
  });

  it('extrahiert Dateinamen mit POSIX-, Windows- und gemischten Trennern', () => {
    expect(basenameOf('/home/user/docs/bericht.pdf')).toBe('bericht.pdf');
    expect(basenameOf('C:\\Users\\chris\\docs\\notizen.txt')).toBe('notizen.txt');
    expect(basenameOf('/mixed\\path/end.csv')).toBe('end.csv');
    expect(basenameOf('datei.md')).toBe('datei.md');
    expect(basenameOf('/nur/ordner/')).toBe('/nur/ordner/');
  });

  it('formatiert Job-Fehler für Strings, Objekte und Sonderfälle', () => {
    expect(formatJobError(null)).toBe('');
    expect(formatJobError(undefined)).toBe('');
    expect(formatJobError('')).toBe('');
    expect(formatJobError('Netzwerkfehler')).toBe('Netzwerkfehler');
    expect(formatJobError({ message: 'Interaktion 404' })).toBe('Interaktion 404');
    expect(formatJobError({ message: '   ', code: 500 })).toBe('{"message":"   ","code":500}');
    expect(formatJobError({ code: 429, detail: 'Limit' })).toBe('{"code":429,"detail":"Limit"}');

    const cyclic: Record<string, unknown> = {};
    cyclic.self = cyclic;
    expect(formatJobError(cyclic)).toBe('[object Object]');
  });
});
