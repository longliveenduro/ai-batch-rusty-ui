import { describe, expect, it } from 'vitest';
import type { ExecutionMode, JobRow, ProviderId } from './api';
import {
  costModePhrase,
  formatAppVersion,
  formatBrandSubtitle,
  formatCreated,
  formatDuration,
  formatInteger,
  formatNumberedFiles,
  formatRawUsage,
  formatSize,
  formatUsd,
  modeLabel,
  providerLabel,
  summarizeRowTokens,
} from './format';

function makeRow(input: number, cached: number, tool = 0): JobRow {
  return {
    key: 'prompt-1',
    prompt: 'Frage',
    text: 'Antwort',
    model: 'gemini-4-carbon',
    finish: 'STOP',
    finish_notice: null,
    usage: { input, cached, thinking: 0, output: 0, tool },
    error: null,
    secs: null,
    files: [],
  };
}

describe('format – Version & Marken-Unterzeile', () => {
  it('normalisiert Versionsstrings und erzeugt die Seitenleisten-Unterzeile', () => {
    expect(formatAppVersion('0.3.0')).toBe('v0.3.0');
    expect(formatAppVersion('v0.4.0-rc.1')).toBe('v0.4.0-rc.1');
    expect(formatAppVersion('0.3.0-dev')).toBe('v0.3.0-dev');
    expect(formatAppVersion('V1.2.3')).toBe('v1.2.3');
    expect(formatAppVersion('')).toBe('');
    expect(formatAppVersion('   ')).toBe('');

    expect(formatBrandSubtitle('0.3.0')).toBe('Ubuntu 26.04 · Wayland · v0.3.0');
    expect(formatBrandSubtitle('v0.4.0-rc.1')).toBe('Ubuntu 26.04 · Wayland · v0.4.0-rc.1');
    expect(formatBrandSubtitle('0.3.0-dev')).toBe('Ubuntu 26.04 · Wayland · v0.3.0-dev');
    expect(formatBrandSubtitle('')).toBe('Ubuntu 26.04 · Wayland');
    expect(formatBrandSubtitle('   ')).toBe('Ubuntu 26.04 · Wayland');
  });
});

describe('format – Labels & Phrasen', () => {
  it('formatiert Anbieter-Labels inkl. Fallback', () => {
    expect(providerLabel('gemini')).toBe('Gemini');
    expect(providerLabel('openai')).toBe('OpenAI');
    expect(providerLabel('claude')).toBe('Claude');
    expect(providerLabel('other' as ProviderId)).toBe('other');
  });

  it('formatiert Betriebsart-Labels inkl. legacy_sync und Fallback', () => {
    expect(modeLabel('batch')).toBe('Batch');
    expect(modeLabel('background')).toBe('Hintergrund (Long Decode)');
    expect(modeLabel('live_chat')).toBe('Live-Chat');
    expect(modeLabel('batch', 'legacy_sync')).toBe('Alt (synchron)');
    expect(modeLabel('background', 'legacy_sync')).toBe('Alt (synchron)');
    expect(modeLabel('batch', 'succeeded')).toBe('Batch');
    expect(modeLabel('custom_mode' as ExecutionMode)).toBe('custom_mode');
  });

  it('formatiert Kosten-Phrasen inkl. legacy_sync und Fallback', () => {
    expect(costModePhrase('batch')).toBe('als Batch');
    expect(costModePhrase('background')).toBe('im Hintergrund-Modus (Standardpreis)');
    expect(costModePhrase('live_chat')).toBe('im Live-Chat');
    expect(costModePhrase('batch', 'legacy_sync')).toBe(
      'zum Standardpreis (älterer synchroner Lauf)',
    );
    expect(costModePhrase('background', 'legacy_sync')).toBe(
      'zum Standardpreis (älterer synchroner Lauf)',
    );
    expect(costModePhrase('background', 'succeeded')).toBe('im Hintergrund-Modus (Standardpreis)');
    expect(costModePhrase('custom_mode' as ExecutionMode)).toBe('custom_mode');
  });
});

describe('format – formatUsd', () => {
  it.each([null, undefined, '', '   ', 'abc', 'NaN', 'Infinity', '-0.01'])(
    'gibt für leere oder ungültige Eingabe %j einen leeren String zurück',
    (raw) => {
      expect(formatUsd(raw)).toBe('');
    },
  );

  it.each([
    ['0', '0,00'],
    ['0.0', '0,00'],
    ['0.0000', '0,00'],
    ['0.000001', '< 0,0001'],
    ['0.000030', '< 0,0001'],
    ['0.0000999', '< 0,0001'],
    ['0.0001', '0,0001'],
    ['12', '12,00'],
    ['0.1', '0,10'],
    ['0.12', '0,12'],
    ['0.123', '0,123'],
    ['0.1234', '0,1234'],
    ['0.12345', '0,1235'],
    ['24.00006', '24,0001'],
    ['1.2300', '1,23'],
    ['  12,50  ', '12,50'],
  ])('formatiert %s als %s', (raw, expected) => {
    expect(formatUsd(raw)).toBe(expected);
  });
});

describe('format – formatCreated', () => {
  const tzFormatter = new Intl.DateTimeFormat('de-DE', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });

  it('behandelt leere und naive ISO-Strings', () => {
    expect(formatCreated('')).toBe('unbekannt');
    expect(formatCreated('   ')).toBe('unbekannt');
    expect(formatCreated('2026-12-19T19:30:45')).toBe('19.12.2026, 19:30');
    expect(formatCreated('2026-12-19 08:05')).toBe('19.12.2026, 08:05');
    expect(formatCreated('2026-12-19')).toBe('19.12.2026');
  });

  it('formatiert ISO-Strings mit Zeitzone laufzeitunabhängig und äquivalent pro Zeitpunkt', () => {
    const utc = '2026-12-19T19:30:00Z';
    const plusTwoSameInstant = '2026-12-19T21:30:00+02:00';
    const minusFiveSameInstant = '2026-12-19T14:30:00-0500';
    const plusTwoDifferentInstant = '2026-12-19T19:30:00+02:00';

    const expectedSame = tzFormatter.format(new Date(utc));
    expect(formatCreated(utc)).toBe(expectedSame);
    expect(formatCreated(plusTwoSameInstant)).toBe(expectedSame);
    expect(formatCreated(minusFiveSameInstant)).toBe(expectedSame);

    expect(formatCreated(plusTwoDifferentInstant)).toBe(
      tzFormatter.format(new Date(plusTwoDifferentInstant)),
    );
    expect(formatCreated(plusTwoDifferentInstant)).not.toBe(expectedSame);
  });

  it('fällt bei ungültigem Zeitzonen-Datum und unbekanntem Format auf den getrimmten Rohwert zurück', () => {
    expect(formatCreated('ungueltigZ')).toBe('ungueltigZ');
    expect(formatCreated('2026-99-99T99:99:99Z')).toBe('2026-99-99T99:99:99Z');
    expect(formatCreated('  19. Dez 2026  ')).toBe('19. Dez 2026');
  });
});

describe('format – Zahlen, Dauer, Dateigröße & Token-Summen', () => {
  it('formatiert Ganzzahlen im deutschen Format', () => {
    expect(formatInteger(0)).toBe('0');
    expect(formatInteger(42)).toBe('42');
    expect(formatInteger(1000)).toBe('1.000');
    expect(formatInteger(32768)).toBe('32.768');
    expect(formatInteger(1234567)).toBe('1.234.567');
  });

  it('formatiert Laufzeiten in Sekunden inkl. 0 s und Tausendertrenner', () => {
    expect(formatDuration(0)).toBe('0 s');
    expect(formatDuration(12)).toBe('12 s');
    expect(formatDuration(3661)).toBe('3.661 s');
  });

  it('formatiert Dateigrößen in Bytes und Kilobytes', () => {
    expect(formatSize(null)).toBe('');
    expect(formatSize(0)).toBe('0 B');
    expect(formatSize(1023)).toBe('1023 B');
    expect(formatSize(1024)).toBe('1.0 KB');
    expect(formatSize(1536)).toBe('1.5 KB');
    expect(formatSize(42120)).toBe('41.1 KB');
  });

  it('summiert Token über Zeilen und berechnet den gerundeten Cache-Anteil', () => {
    expect(summarizeRowTokens([])).toEqual({
      input: 0,
      cached: 0,
      tool: 0,
      cachePercent: null,
    });

    expect(summarizeRowTokens([makeRow(0, 0, 250)])).toEqual({
      input: 0,
      cached: 0,
      tool: 250,
      cachePercent: null,
    });

    expect(summarizeRowTokens([makeRow(1000, 300, 120), makeRow(500, 200, 80)])).toEqual({
      input: 1500,
      cached: 500,
      tool: 200,
      cachePercent: 33,
    });

    expect(summarizeRowTokens([makeRow(3, 2)])).toEqual({
      input: 3,
      cached: 2,
      tool: 0,
      cachePercent: 67,
    });

    expect(summarizeRowTokens([makeRow(400, 400)])).toEqual({
      input: 400,
      cached: 400,
      tool: 0,
      cachePercent: 100,
    });
  });

  it('formatiert nummerierte Dateilisten und prüft/formatiert Roh-Usage-JSON', () => {
    expect(formatNumberedFiles([])).toBe('keine');
    expect(formatNumberedFiles(['bericht.pdf', 'daten.csv'])).toBe(
      '1. bericht.pdf, 2. daten.csv',
    );

    expect(formatRawUsage(undefined)).toBeNull();
    expect(formatRawUsage(null)).toBeNull();
    expect(formatRawUsage('')).toBeNull();
    expect(formatRawUsage('   ')).toBeNull();
    expect(formatRawUsage({})).toBeNull();
    expect(formatRawUsage([])).toBeNull();

    const claudeRaw = {
      input_tokens: 120,
      cache_creation: {
        ephemeral_5m_input_tokens: 10,
        ephemeral_1h_input_tokens: 45,
      },
    };
    expect(formatRawUsage(claudeRaw)).toBe(JSON.stringify(claudeRaw, null, 2));
    expect(formatRawUsage(['detail'])).toBe(JSON.stringify(['detail'], null, 2));
    expect(formatRawUsage(42)).toBe('42');
    expect(formatRawUsage('raw-text')).toBe('"raw-text"');
  });
});
