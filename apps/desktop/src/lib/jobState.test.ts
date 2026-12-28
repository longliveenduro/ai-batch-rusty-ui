import { describe, expect, it } from 'vitest';
import {
  STANDARD_EFFORT,
  buildLabelChosenNotice,
  countPrompts,
  createSubmitNoticeGuard,
  defaultEffortForModel,
  defaultMaxOutputTokens,
  isTerminalJobStatus,
  matchesSubmittedJob,
  omitKeys,
  replaceJobRowFile,
  resolveSelectedJobName,
  resolveSubmittedJobUpdate,
  shouldDismissSubmitNotice,
  unreadyProviderHint,
  type ComposerDraft,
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

  it('erkennt terminale Job-Status zuverlässig', () => {
    expect(isTerminalJobStatus('succeeded')).toBe(true);
    expect(isTerminalJobStatus('failed')).toBe(true);
    expect(isTerminalJobStatus('cancelled')).toBe(true);
    expect(isTerminalJobStatus('expired')).toBe(true);

    expect(isTerminalJobStatus('submitting')).toBe(false);
    expect(isTerminalJobStatus('running')).toBe(false);
    expect(isTerminalJobStatus('legacy_sync')).toBe(false);
    expect(isTerminalJobStatus('unknown')).toBe(false);
  });

  it('löst Status-Updates für den zuletzt gestarteten Job korrekt auf', () => {
    expect(
      resolveSubmittedJobUpdate(
        { kind: 'updated', name: 'batches/1', previous_name: null, status: 'succeeded' },
        null,
      ),
    ).toEqual({ nextSubmittedName: null, shouldClearNotice: false });

    expect(
      resolveSubmittedJobUpdate(
        { kind: 'updated', name: 'batches/other', previous_name: null, status: 'succeeded' },
        'batches/mine',
      ),
    ).toEqual({ nextSubmittedName: 'batches/mine', shouldClearNotice: false });

    expect(
      resolveSubmittedJobUpdate(
        { kind: 'updated', name: 'batches/mine', previous_name: 'lokal/p1', status: 'running' },
        'lokal/p1',
      ),
    ).toEqual({ nextSubmittedName: 'batches/mine', shouldClearNotice: false });

    for (const status of ['succeeded', 'failed', 'cancelled', 'expired'] as const) {
      expect(
        resolveSubmittedJobUpdate(
          { kind: 'updated', name: 'batches/mine', previous_name: null, status },
          'batches/mine',
        ),
      ).toEqual({ nextSubmittedName: null, shouldClearNotice: true });
    }

    expect(
      resolveSubmittedJobUpdate(
        { kind: 'updated', name: 'lokal/p1', previous_name: null, status: 'failed' },
        'lokal/p1',
      ),
    ).toEqual({ nextSubmittedName: null, shouldClearNotice: true });
  });

  it('steuert das Ausblenden von Submit-Hinweisen im Modus any_change und files_only', () => {
    const baseDraft: ComposerDraft = {
      provider: 'gemini',
      mode: 'batch',
      model: 'gemini-4-carbon',
      files: ['/tmp/a.pdf'],
      system: 'Kurz',
      promptsText: 'Prompt',
      effort: 'high',
      maxOutputTokens: 32768,
      jobLabel: '',
      enablePromptCache: false,
      enableCodeExecution: false,
      autoName: true,
      nameModel: 'gemini-3.5-flash-lite',
      nameThink: 'medium',
    };

    expect(shouldDismissSubmitNotice(null, baseDraft)).toBe(false);

    const anyGuard = createSubmitNoticeGuard(baseDraft, 'any_change');
    expect(shouldDismissSubmitNotice(anyGuard, { ...baseDraft, files: ['/tmp/a.pdf'] })).toBe(
      false,
    );

    const mutations: Partial<ComposerDraft>[] = [
      { provider: 'claude' },
      { mode: 'background' },
      { model: 'gemini-4-neon' },
      { files: ['/tmp/a.pdf', '/tmp/b.pdf'] },
      { files: [] },
      { system: 'Ausführlich' },
      { promptsText: 'Neuer Prompt' },
      { effort: 'low' },
      { maxOutputTokens: 65536 },
      { maxOutputTokens: null },
      { jobLabel: 'Titel' },
      { enablePromptCache: true },
      { enableCodeExecution: true },
      { autoName: false },
      { nameModel: 'gemini-custom' },
      { nameThink: 'low' },
    ];
    for (const patch of mutations) {
      expect(shouldDismissSubmitNotice(anyGuard, { ...baseDraft, ...patch })).toBe(true);
    }

    const filesGuard = createSubmitNoticeGuard(baseDraft, 'files_only');
    expect(shouldDismissSubmitNotice(filesGuard, { ...baseDraft, files: ['/tmp/a.pdf'] })).toBe(
      false,
    );
    expect(
      shouldDismissSubmitNotice(filesGuard, {
        ...baseDraft,
        promptsText: 'Geändert',
        system: 'Neu',
        effort: 'low',
        maxOutputTokens: 8192,
        jobLabel: 'Anderer Name',
        enablePromptCache: true,
        enableCodeExecution: true,
        mode: 'background',
        model: 'gemini-4-neon',
        autoName: false,
        nameModel: 'custom',
        nameThink: 'high',
      }),
    ).toBe(false);
    expect(shouldDismissSubmitNotice(filesGuard, { ...baseDraft, files: ['/tmp/b.pdf'] })).toBe(
      true,
    );
    expect(shouldDismissSubmitNotice(filesGuard, { ...baseDraft, files: [] })).toBe(true);
  });
});
