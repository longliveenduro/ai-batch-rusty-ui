import { describe, expect, it, vi } from 'vitest';
import {
  DEFAULT_NAME_MODEL,
  DEFAULT_NAME_THINK,
  NAME_THINK_LEVELS,
  defaultNamingSettings,
  describeAutoNamingBadge,
  formatDefaultLabel,
  loadNamingSettings,
  saveNamingSettings,
} from './naming';

const STORAGE_KEY = 'aibui.naming_settings.v1';

describe('naming – Einstellungen & Persistenz', () => {
  it('liefert Defaults bei leerem localStorage', () => {
    expect(defaultNamingSettings()).toEqual({
      autoName: true,
      nameModel: 'gemini-3.5-flash-lite',
      nameThink: 'medium',
    });
    expect(loadNamingSettings()).toEqual({
      autoName: true,
      nameModel: DEFAULT_NAME_MODEL,
      nameThink: DEFAULT_NAME_THINK,
    });
  });

  it('speichert und lädt Einstellungen im Roundtrip inkl. Trimmen und aller Denktiefen', () => {
    for (const level of NAME_THINK_LEVELS) {
      saveNamingSettings({
        autoName: false,
        nameModel: '  gemini-3.8-flash  ',
        nameThink: level,
      });
      expect(loadNamingSettings()).toEqual({
        autoName: false,
        nameModel: 'gemini-3.8-flash',
        nameThink: level,
      });
    }
  });

  it('fällt bei ungültigem JSON oder Nicht-Objekt-JSON auf Defaults zurück', () => {
    window.localStorage.setItem(STORAGE_KEY, '{kaputt');
    expect(loadNamingSettings()).toEqual(defaultNamingSettings());

    window.localStorage.setItem(STORAGE_KEY, 'null');
    expect(loadNamingSettings()).toEqual(defaultNamingSettings());
  });

  it('ersetzt nur ungültige Einzelfelder und behält gültige Geschwisterfelder', () => {
    window.localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({
        autoName: 'yes',
        nameModel: '   ',
        nameThink: 'extreme',
      }),
    );
    expect(loadNamingSettings()).toEqual(defaultNamingSettings());

    window.localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({
        autoName: false,
        nameModel: 'custom-namer',
        nameThink: 'extreme',
      }),
    );
    expect(loadNamingSettings()).toEqual({
      autoName: false,
      nameModel: 'custom-namer',
      nameThink: DEFAULT_NAME_THINK,
    });

    window.localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({
        autoName: 'invalid',
        nameModel: '  kept-model ',
        nameThink: 'high',
      }),
    );
    expect(loadNamingSettings()).toEqual({
      autoName: true,
      nameModel: 'kept-model',
      nameThink: 'high',
    });
  });

  it('fängt localStorage-Fehler in loadNamingSettings und saveNamingSettings ab', () => {
    const getItemSpy = vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('Storage gesperrt');
    });
    expect(loadNamingSettings()).toEqual(defaultNamingSettings());
    getItemSpy.mockRestore();

    const setItemSpy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('QuotaExceededError');
    });
    expect(() =>
      saveNamingSettings({
        autoName: false,
        nameModel: 'gemini-3.5-flash-lite',
        nameThink: 'low',
      }),
    ).not.toThrow();
    setItemSpy.mockRestore();
  });
});

describe('naming – formatDefaultLabel', () => {
  const sampleDate = new Date(2026, 2, 5, 7, 9, 0); // 05.03.2026 07:09

  it('formatiert Gemini Batch mit führenden Nullen', () => {
    expect(formatDefaultLabel('gemini', 'batch', true, sampleDate)).toBe('gemini-20260305-0709');
  });

  it('verwendet das Präfix background- nur bei Hintergrund-Modus und hasBackground', () => {
    expect(formatDefaultLabel('gemini', 'background', true, sampleDate)).toBe(
      'background-gemini-20260305-0709',
    );
    expect(formatDefaultLabel('openai', 'background', false, sampleDate)).toBe(
      'openai-20260305-0709',
    );
    expect(formatDefaultLabel('claude', 'background', false, sampleDate)).toBe(
      'claude-20260305-0709',
    );
  });

  it('verwendet bei live_chat kein background-Präfix', () => {
    expect(formatDefaultLabel('gemini', 'live_chat', true, sampleDate)).toBe(
      'gemini-20260305-0709',
    );
  });
});

describe('naming – describeAutoNamingBadge', () => {
  it('liefert An, Key fehlt und Aus mit passendem Farbton', () => {
    expect(describeAutoNamingBadge(true, true)).toEqual({ label: 'An', tone: 'ok' });
    expect(describeAutoNamingBadge(true, false)).toEqual({ label: 'Key fehlt', tone: 'warn' });
    expect(describeAutoNamingBadge(false, true)).toEqual({ label: 'Aus', tone: '' });
    expect(describeAutoNamingBadge(false, false)).toEqual({ label: 'Aus', tone: '' });
  });
});
