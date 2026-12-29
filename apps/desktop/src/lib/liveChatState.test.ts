import { describe, expect, it } from 'vitest';
import { makeJobEntry } from '../test/tauriMock';
import type { JobRow, LiveChatSeed } from './api';
import {
  activeLiveChatNoticeGuardMode,
  applyLiveChatEvent,
  bindStartedTurn,
  canRetryTurn,
  canSendLiveChat,
  clearLiveChatNotice,
  createLiveChatNoticeGuard,
  emptyLiveChatSnapshot,
  failPendingTurn,
  replaceTurnFile,
  replayLiveChatEvents,
  resolveLiveChatLabelEvent,
  seedNoticeDismissMode,
  seedTurnsForNextSend,
  setLiveChatSnapshotNotice,
  shouldDismissLiveChatNotice,
  startPendingTurn,
  startRetryTurn,
  toSeedTurns,
  turnsFromJob,
  turnsFromSeed,
  type LiveChatDraft,
  type LiveChatSnapshot,
} from './liveChatState';

const sampleRow = (overrides: Partial<JobRow> = {}): JobRow => ({
  key: 'prompt-1',
  prompt: 'Hallo',
  text: 'Antwort',
  thinking: 'Gedanke',
  model: 'gemini-4-carbon',
  finish: 'STOP',
  finish_notice: null,
  usage: { input: 10, cached: 0, thinking: 3, output: 7, tool: 0 },
  error: null,
  secs: 2,
  files: [],
  ...overrides,
});

describe('liveChatState', () => {
  it('wandelt JobEntry und LiveChatSeed verlustfrei in Runden und Seed-Runden um', () => {
    const file = {
      id: 'f1',
      name: 'bild-1.png',
      path: 'artifacts/live/1/prompt-1/f1/bild-1.png',
      size: 123,
      error: null,
    };
    const job = makeJobEntry({ rows: [sampleRow({ files: [file] })] });
    const jobTurns = turnsFromJob(job);
    expect(jobTurns).toHaveLength(1);
    expect(jobTurns[0].thinking).toBe('Gedanke');
    expect(jobTurns[0].files).toEqual([file]);
    expect(jobTurns[0].streaming).toBe(false);

    const seed: LiveChatSeed = {
      provider: 'gemini',
      model: 'gemini-4-carbon',
      label: 'Chat: Test',
      system: '',
      think: 'high',
      max_out: 4096,
      file_paths: [],
      missing_files: [],
      turns: [{ prompt: 'F1', text: 'A1', thinking: 'T1', model: 'gemini-4-carbon' }],
      note: 'Vorbereitet',
    };
    const seedTurns = turnsFromSeed(seed);
    expect(seedTurns[0].key).toBe('prompt-1');
    expect(seedTurns[0].thinking).toBe('T1');
    expect(toSeedTurns(seedTurns)).toEqual(seed.turns);
  });

  it('verarbeitet alle 6 Event-Arten, ignoriert fremde session_id und spielt gepufferte Events ab', () => {
    let snap = startPendingTurn(emptyLiveChatSnapshot(), 'pending-1', 'Frage', 'gemini-4-carbon');
    // Fremde session_id vor Binding wird ignoriert
    const ignored = applyLiveChatEvent(snap, {
      kind: 'text_delta',
      session_id: 'live/other',
      row_key: 'prompt-1',
      text: 'NOPE',
    });
    expect(ignored).toBe(snap);

    snap = bindStartedTurn(snap, 'pending-1', 'live/s1', 'prompt-1');
    snap = replayLiveChatEvents(snap, [
      { kind: 'progress', session_id: 'live/s1', step: 'Lade Datei hoch' },
      { kind: 'thinking_delta', session_id: 'live/s1', row_key: 'prompt-1', text: 'Plan ' },
      { kind: 'text_delta', session_id: 'live/s1', row_key: 'prompt-1', text: 'Hi ' },
      { kind: 'text_delta', session_id: 'live/s1', row_key: 'prompt-1', text: 'Welt' },
    ]);
    expect(snap.progress).toBe('Lade Datei hoch');
    expect(snap.turns[0].thinking).toBe('Plan ');
    expect(snap.turns[0].text).toBe('Hi Welt');

    // Completed setzt streaming auf false und leert progress
    const artifactFile = {
      id: 'f2',
      name: 'plot.png',
      path: 'artifacts/live/s1/prompt-1/f2/plot.png',
      size: 42,
      error: null,
    };
    const done = applyLiveChatEvent(snap, {
      kind: 'completed',
      session_id: 'live/s1',
      row_key: 'prompt-1',
      row: sampleRow({ text: 'Hi Welt', thinking: 'Plan ', files: [artifactFile] }),
    });
    expect(done.streaming).toBe(false);
    expect(done.progress).toBe('');
    expect(done.notice).toBeNull();
    expect(done.turns[0].files).toEqual([artifactFile]);

    // Cancelled zeigt Hinweis
    const cancelled = applyLiveChatEvent(snap, {
      kind: 'cancelled',
      session_id: 'live/s1',
      row_key: 'prompt-1',
      row: sampleRow({ text: 'Hi ', finish: 'CANCELLED' }),
    });
    expect(cancelled.streaming).toBe(false);
    expect(cancelled.notice?.kind).toBe('warn');

    // PAUSE_TURN zeigt Warnhinweis trotz Completed-Event
    const paused = applyLiveChatEvent(snap, {
      kind: 'completed',
      session_id: 'live/s1',
      row_key: 'prompt-1',
      row: sampleRow({ text: 'Teil', finish: 'PAUSE_TURN' }),
    });
    expect(paused.streaming).toBe(false);
    expect(paused.notice?.kind).toBe('warn');
    expect(paused.notice?.text).toContain('pause_turn');

    // Failed zeigt Fehlertext
    const failed = applyLiveChatEvent(snap, {
      kind: 'failed',
      session_id: 'live/s1',
      row_key: 'prompt-1',
      row: sampleRow({ text: 'Hi ', finish: 'FAILED', error: 'Boom' }),
      message: 'Boom',
    });
    expect(failed.streaming).toBe(false);
    expect(failed.notice).toEqual({ kind: 'err', text: 'Boom' });
    expect(failed.turns[0].error).toBe('Boom');

    // failPendingTurn entfernt die vorläufige Runde
    const pending = startPendingTurn(emptyLiveChatSnapshot(), 'pending-9', 'Test', 'm');
    const reverted = failPendingTurn(pending, 'pending-9', 'Key fehlt');
    expect(reverted.turns).toHaveLength(0);
    expect(reverted.notice).toEqual({ kind: 'err', text: 'Key fehlt' });
  });

  it('prüft canSendLiveChat korrekt', () => {
    expect(canSendLiveChat(true, true, 0, 'Hallo', false)).toBe(true);
    expect(canSendLiveChat(false, true, 0, 'Hallo', false)).toBe(false);
    expect(canSendLiveChat(true, false, 0, 'Hallo', false)).toBe(false);
    expect(canSendLiveChat(true, true, 1, 'Hallo', false)).toBe(false);
    expect(canSendLiveChat(true, true, 0, '   ', false)).toBe(false);
    expect(canSendLiveChat(true, true, 0, 'Hallo', true)).toBe(false);
  });

  it('unterstützt Retry-Statuswechsel und canRetryTurn', () => {
    const snap: LiveChatSnapshot = {
      sessionId: 'live/r1',
      streaming: false,
      progress: 'Alt',
      notice: { kind: 'err', text: 'Fehler' },
      turns: [
        {
          key: 'prompt-1',
          prompt: 'Erste Frage',
          text: 'Erste Antwort',
          thinking: '',
          model: 'gemini-4-carbon',
          finish: 'STOP',
          usage: null,
          error: '',
          secs: 1,
          files: [],
          streaming: false,
        },
        {
          key: 'prompt-2',
          prompt: 'Zweite Frage',
          text: 'Teiltext',
          thinking: 'Teilgedanke',
          model: 'gemini-4-carbon',
          finish: 'CANCELLED',
          usage: { input: 5, cached: 0, thinking: 1, output: 2, tool: 0 },
          error: 'Abgebrochen',
          secs: 3,
          files: [
            {
              id: 'old-f',
              name: 'alt.png',
              path: 'artifacts/live/r1/prompt-2/old-f/alt.png',
              size: 10,
              error: null,
            },
          ],
          streaming: false,
        },
      ],
    };

    expect(canRetryTurn(snap, 0)).toBe(false);
    expect(canRetryTurn(snap, 1)).toBe(true);
    expect(canRetryTurn({ ...snap, sessionId: null }, 1)).toBe(false);
    expect(canRetryTurn({ ...snap, streaming: true }, 1)).toBe(false);

    const retrying = startRetryTurn(snap, 'prompt-2', 'gemini-4-neon');
    expect(retrying.streaming).toBe(true);
    expect(retrying.progress).toBe('');
    expect(retrying.notice).toBeNull();
    expect(retrying.turns[0].text).toBe('Erste Antwort');
    expect(retrying.turns[1]).toMatchObject({
      key: 'prompt-2',
      prompt: 'Zweite Frage',
      text: '',
      thinking: '',
      model: 'gemini-4-neon',
      finish: '',
      usage: null,
      error: '',
      secs: null,
      files: [],
      streaming: true,
    });
  });

  it('ersetzt gezielt eine Datei via replaceTurnFile ohne andere Daten zu ändern', () => {
    const okFile = {
      id: 'f-ok',
      name: 'ok.txt',
      path: 'artifacts/live/r1/prompt-1/f-ok/ok.txt',
      size: 10,
      error: null,
    };
    const failFile = {
      id: 'f-fail',
      name: 'chart.png',
      path: null,
      size: null,
      error: 'HTTP 500',
    };
    const healedFile = {
      id: 'f-fail',
      name: 'chart.png',
      path: 'artifacts/live/r1/prompt-1/f-fail/chart.png',
      size: 99,
      error: null,
    };
    const snap: LiveChatSnapshot = {
      sessionId: 'live/r1',
      streaming: false,
      progress: '',
      notice: null,
      turns: [
        {
          key: 'prompt-1',
          prompt: 'F1',
          text: 'Antwort 1',
          thinking: 'Gedanke',
          model: 'claude-sonnet-5-5',
          finish: 'STOP',
          usage: { input: 5, cached: 0, thinking: 0, output: 2, tool: 0 },
          error: '',
          secs: 1,
          files: [failFile, okFile],
          streaming: false,
        },
        {
          key: 'prompt-2',
          prompt: 'F2',
          text: 'Antwort 2',
          thinking: '',
          model: 'claude-sonnet-5-5',
          finish: 'STOP',
          usage: null,
          error: '',
          secs: 1,
          files: [failFile],
          streaming: false,
        },
      ],
    };

    const next = replaceTurnFile(snap, 'prompt-1', healedFile);
    expect(next.turns[0].text).toBe('Antwort 1');
    expect(next.turns[0].files).toEqual([healedFile, okFile]);
    expect(next.turns[1].files).toEqual([failFile]);
    expect(snap.turns[0].files[0]).toEqual(failFile);
  });

  it('steuert Notice-Guards für any_change und files_only sowie Guard-Modus', () => {
    const baseDraft: LiveChatDraft = {
      provider: 'gemini',
      model: 'gemini-4-carbon',
      files: ['/tmp/a.pdf'],
      system: 'Kurz',
      draftMessage: 'Hallo',
      effort: 'high',
      maxOutputTokens: 32768,
      chatLabel: '',
      enablePromptCache: false,
      enableCodeExecution: false,
      autoName: true,
      nameModel: 'gemini-3.5-flash-lite',
      nameThink: 'medium',
    };

    expect(shouldDismissLiveChatNotice(null, baseDraft)).toBe(false);
    expect(activeLiveChatNoticeGuardMode(null, baseDraft)).toBeNull();

    const anyGuard = createLiveChatNoticeGuard(baseDraft, 'any_change');
    expect(shouldDismissLiveChatNotice(anyGuard, { ...baseDraft, files: ['/tmp/a.pdf'] })).toBe(
      false,
    );
    expect(activeLiveChatNoticeGuardMode(anyGuard, baseDraft)).toBe('any_change');

    const mutations: Partial<LiveChatDraft>[] = [
      { provider: 'claude' },
      { model: 'gemini-4-neon' },
      { files: ['/tmp/a.pdf', '/tmp/b.pdf'] },
      { files: [] },
      { system: 'Neu' },
      { draftMessage: 'Weiter' },
      { effort: 'low' },
      { maxOutputTokens: 16384 },
      { maxOutputTokens: null },
      { chatLabel: 'Titel' },
      { enablePromptCache: true },
      { enableCodeExecution: true },
      { autoName: false },
      { nameModel: 'custom-namer' },
      { nameThink: 'low' },
    ];
    for (const patch of mutations) {
      const changed = { ...baseDraft, ...patch };
      expect(shouldDismissLiveChatNotice(anyGuard, changed)).toBe(true);
      expect(activeLiveChatNoticeGuardMode(anyGuard, changed)).toBeNull();
    }

    const filesGuard = createLiveChatNoticeGuard(baseDraft, 'files_only');
    expect(activeLiveChatNoticeGuardMode(filesGuard, baseDraft)).toBe('files_only');
    expect(
      shouldDismissLiveChatNotice(filesGuard, {
        ...baseDraft,
        draftMessage: 'Geändert',
        system: 'Andere Systemregel',
        effort: 'low',
        maxOutputTokens: 8192,
        chatLabel: 'Neuer Titel',
        enablePromptCache: true,
        enableCodeExecution: true,
        model: 'gemini-4-neon',
        autoName: false,
        nameModel: 'custom',
        nameThink: 'high',
      }),
    ).toBe(false);
    expect(shouldDismissLiveChatNotice(filesGuard, { ...baseDraft, files: ['/tmp/b.pdf'] })).toBe(
      true,
    );
    expect(shouldDismissLiveChatNotice(filesGuard, { ...baseDraft, files: [] })).toBe(true);
    expect(
      activeLiveChatNoticeGuardMode(filesGuard, { ...baseDraft, files: ['/tmp/b.pdf'] }),
    ).toBeNull();
  });

  it('leitet Seed-Modus, Notice-Updates und Seed-Turns korrekt ab', () => {
    expect(seedNoticeDismissMode({ missing_files: [] })).toBe('any_change');
    expect(seedNoticeDismissMode({ missing_files: ['fehlt.pdf'] })).toBe('files_only');

    const empty = emptyLiveChatSnapshot();
    expect(clearLiveChatNotice(empty)).toBe(empty);

    const withNotice = setLiveChatSnapshotNotice(empty, { kind: 'ok', text: 'Gespeichert' });
    expect(withNotice.notice).toEqual({ kind: 'ok', text: 'Gespeichert' });
    expect(clearLiveChatNotice(withNotice).notice).toBeNull();

    const turn = {
      key: 'prompt-1',
      prompt: 'P',
      text: 'A',
      thinking: 'T',
      model: 'gemini-4-carbon',
      finish: 'STOP',
      usage: null,
      error: '',
      secs: null,
      files: [],
      streaming: false,
    };
    expect(seedTurnsForNextSend({ sessionId: null, turns: [turn] })).toEqual([
      { prompt: 'P', text: 'A', thinking: 'T', model: 'gemini-4-carbon' },
    ]);
    expect(seedTurnsForNextSend({ sessionId: 'live/1', turns: [turn] })).toEqual([]);
  });

  it('löst label_chosen-Events anhand aktiver und verfolgter Sitzung auf', () => {
    expect(
      resolveLiveChatLabelEvent({ name: 'live/1', generated: true }, null, 'live/1', ''),
    ).toEqual({ shouldSyncLabel: false, shouldShowNotice: false });

    expect(
      resolveLiveChatLabelEvent({ name: 'live/old', generated: true }, 'live/new', 'live/old', ''),
    ).toEqual({ shouldSyncLabel: false, shouldShowNotice: false });

    expect(
      resolveLiveChatLabelEvent({ name: 'live/1', generated: true }, 'live/1', 'live/1', ''),
    ).toEqual({ shouldSyncLabel: true, shouldShowNotice: true });

    expect(
      resolveLiveChatLabelEvent({ name: 'live/1', generated: true }, 'live/1', 'live/1', 'Eigener'),
    ).toEqual({ shouldSyncLabel: false, shouldShowNotice: true });

    expect(
      resolveLiveChatLabelEvent({ name: 'live/1', generated: true }, 'live/1', null, ''),
    ).toEqual({ shouldSyncLabel: true, shouldShowNotice: false });

    expect(
      resolveLiveChatLabelEvent({ name: 'live/1', generated: false }, 'live/1', 'live/1', ''),
    ).toEqual({ shouldSyncLabel: false, shouldShowNotice: true });
  });
});
