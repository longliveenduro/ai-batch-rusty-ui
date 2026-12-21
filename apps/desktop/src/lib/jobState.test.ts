import { describe, expect, it } from 'vitest';
import {
  STANDARD_EFFORT,
  buildLabelChosenNotice,
  countPrompts,
  defaultEffortForModel,
  defaultMaxOutputTokens,
  matchesSubmittedJob,
  omitKeys,
  resolveSelectedJobName,
  unreadyProviderHint,
} from './jobState';
import { defaultModels, defaultProviders, makeJobEntry } from '../test/tauriMock';

describe('jobState', () => {
  it('entfernt benannte Schlüssel ohne das Ausgangsobjekt zu verändern', () => {
    const original = { a: '1', b: '2', c: '3' };
    expect(omitKeys(original, 'a', null, undefined, 'c')).toEqual({ b: '2' });
    expect(original).toEqual({ a: '1', b: '2', c: '3' });
  });

  it('bestimmt Standard-Limit für max_output_tokens je Anbieter und Betriebsart', () => {
    const gemini = defaultProviders().find((p) => p.provider === 'gemini');
    const openai = defaultProviders().find((p) => p.provider === 'openai');
    expect(defaultMaxOutputTokens(undefined, 'batch')).toBeNull();
    expect(defaultMaxOutputTokens(gemini, 'background')).toBe(262144);
    expect(defaultMaxOutputTokens(gemini, 'batch')).toBe(32768);
    expect(defaultMaxOutputTokens(openai, 'background')).toBe(32768);
    expect(
      defaultMaxOutputTokens({ ...gemini!, max_output_tokens_batch: 8192 }, 'batch'),
    ).toBe(8192);
  });

  it('löst die ausgewählte Job-ID konsistent auf', () => {
    const rows = [makeJobEntry({ name: 'batches/1' }), makeJobEntry({ name: 'batches/2' })];
    expect(resolveSelectedJobName(rows, 'batches/1', '', 'demo/x', 'batches/2')).toBe('batches/2');
    expect(resolveSelectedJobName(rows, 'batches/2', '', 'demo/x', 'batches/missing')).toBe(
      'batches/2',
    );
    expect(resolveSelectedJobName(rows, 'batches/old', '', 'demo/x')).toBe('batches/1');
    expect(resolveSelectedJobName([], 'batches/old', '', 'demo/x')).toBe('demo/x');
    expect(resolveSelectedJobName([], 'batches/old', 'suchwort', 'demo/x')).toBe('batches/old');
  });

  it('prüft Zugehörigkeit von Events zum zuletzt gestarteten Job', () => {
    expect(matchesSubmittedJob({ name: 'batches/1', previous_name: null }, null)).toBe(false);
    expect(matchesSubmittedJob({ name: 'batches/1', previous_name: null }, 'batches/1')).toBe(true);
    expect(
      matchesSubmittedJob({ name: 'batches/1', previous_name: 'lokal/p1' }, 'lokal/p1'),
    ).toBe(true);
    expect(
      matchesSubmittedJob({ name: 'batches/2', previous_name: 'lokal/p2' }, 'lokal/p1'),
    ).toBe(false);
  });

  it('erzeugt passende Statusmeldungen für label_chosen-Events', () => {
    expect(
      buildLabelChosenNotice({
        kind: 'label_chosen',
        name: 'batches/1',
        previous_name: null,
        label: 'fallback',
        generated: false,
        warning: '429 Quota.',
      }),
    ).toEqual({
      kind: 'warn',
      text: '429 Quota. Der Eintrag heißt „fallback“. Im Tab „Jobs & Ergebnisse“ lässt sich der Name ändern.',
    });

    expect(
      buildLabelChosenNotice({
        kind: 'label_chosen',
        name: 'batches/1',
        previous_name: null,
        label: 'Titel A',
        generated: true,
        warning: null,
      }),
    ).toEqual({
      kind: 'ok',
      text: 'Job gestartet. Name aus dem Prompt erzeugt: „Titel A“. Im Tab „Jobs & Ergebnisse“ lässt er sich ändern.',
    });

    expect(
      buildLabelChosenNotice({
        kind: 'label_chosen',
        name: 'batches/1',
        previous_name: null,
        label: 'Eigener Titel',
        generated: false,
        warning: null,
      }),
    ).toBeNull();
  });

  it('zählt Prompts getrennt durch --- und liefert passende Hinweise für unfertige Anbieter', () => {
    expect(countPrompts('   \n---\n  ')).toBe(0);
    expect(countPrompts('Eins\n---\nZwei\n  ---  \nDrei')).toBe(3);

    const [gemini, openai, claude] = defaultProviders();
    expect(unreadyProviderHint(null)).toBe('');
    expect(unreadyProviderHint(gemini)).toBe('');
    expect(unreadyProviderHint(openai)).toMatch(/Issue #4/);
    expect(unreadyProviderHint(claude)).toMatch(/Issue #5/);
    expect(unreadyProviderHint({ ...claude, provider: 'custom' as never, display_name: 'Acme' })).toBe(
      'Acme ist noch nicht angebunden.',
    );
  });

  it('bestimmt die Standard-Denktiefe je Modell', () => {
    const geminiModels = defaultModels().gemini;
    expect(defaultEffortForModel(geminiModels, 'gemini-4-carbon')).toBe('high');
    expect(defaultEffortForModel(geminiModels, 'gemini-4-neon')).toBe(STANDARD_EFFORT);
    expect(defaultEffortForModel(geminiModels, 'unbekanntes-modell')).toBe(STANDARD_EFFORT);
    expect(defaultEffortForModel([], 'gemini-4-carbon')).toBe(STANDARD_EFFORT);
  });
});
