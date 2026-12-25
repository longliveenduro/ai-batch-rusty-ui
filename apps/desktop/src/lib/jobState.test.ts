import { describe, expect, it } from 'vitest';
import {
  STANDARD_EFFORT,
  buildLabelChosenNotice,
  countPrompts,
  defaultEffortForModel,
  defaultMaxOutputTokens,
  matchesSubmittedJob,
  omitKeys,
  replaceJobRowFile,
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

  it('ersetzt gezielt eine einzelne RowFile via replaceJobRowFile ohne Nebeneffekte', () => {
    const failFile = { id: 'f1', name: 'a.pdf', path: null, size: null, error: 'HTTP 500' };
    const sibling = { id: 'f2', name: 'b.png', path: 'artifacts/j1/p1/f2/b.png', size: 7, error: null };
    const healed = { id: 'f1', name: 'a.pdf', path: 'artifacts/j1/p1/f1/a.pdf', size: 42, error: null };
    const job1 = makeJobEntry({
      name: 'live/j1',
      rows: [
        {
          ...makeJobEntry().rows[0],
          key: 'prompt-1',
          files: [failFile, sibling],
        },
      ],
    });
    const job2 = makeJobEntry({
      name: 'live/j2',
      rows: [{ ...makeJobEntry().rows[0], key: 'prompt-1', files: [failFile] }],
    });

    const next = replaceJobRowFile([job1, job2], 'live/j1', 'prompt-1', healed);
    expect(next[0].rows[0].files).toEqual([healed, sibling]);
    expect(next[1].rows[0].files).toEqual([failFile]);
    expect(job1.rows[0].files[0]).toEqual(failFile);
  });
});
