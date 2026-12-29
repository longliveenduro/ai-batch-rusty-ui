import { describe, expect, it } from 'vitest';
import {
  LONG_CHAT_CHAR_THRESHOLD,
  LONG_CHAT_INPUT_TOKEN_THRESHOLD,
  LONG_CHAT_TURN_THRESHOLD,
  buildLiveChatLabelNotice,
  evaluateLongChatWarning,
  formatLiveChatOptionsSummary,
  formatLiveChatTranscript,
  formatLongChatStats,
  needsNewChatConfirmation,
  newChatConfirmMessage,
} from './liveChatFormat';
import type { LiveChatTurn } from './liveChatState';

function makeTurn(overrides: Partial<LiveChatTurn> = {}): LiveChatTurn {
  return {
    key: 'prompt-1',
    prompt: 'Frage',
    text: 'Antwort',
    thinking: 'Interner Denkprozess',
    model: 'gemini-4-carbon',
    finish: 'STOP',
    usage: null,
    error: '',
    secs: 1,
    files: [],
    streaming: false,
    ...overrides,
  };
}

describe('liveChatFormat', () => {
  it('formatiert den Verlauf als flaches Markdown ohne Denkprozess', () => {
    expect(formatLiveChatTranscript([])).toBe('');

    const md = formatLiveChatTranscript(
      [
        makeTurn({ prompt: 'Erste Frage', text: 'Erste Antwort\n' }),
        makeTurn({
          key: 'prompt-2',
          prompt: 'Zweite Frage',
          text: 'Teiltext',
          finish: 'CANCELLED',
          model: 'gpt-6.3-astra',
        }),
        makeTurn({
          key: 'prompt-6',
          prompt: 'Pausierte Frage',
          text: 'Halbfertig',
          finish: 'PAUSE_TURN',
          model: 'claude-sonnet-5-5',
        }),
        makeTurn({
          key: 'prompt-3',
          prompt: 'Dritte Frage',
          text: '',
          error: 'Timeout',
          model: '',
        }),
        makeTurn({ key: 'prompt-4', prompt: 'Leere Runde', text: '', finish: 'STOP' }),
        makeTurn({
          key: 'prompt-5',
          prompt: 'Nur Datei',
          text: '',
          finish: 'STOP',
          files: [
            { id: 'f1', name: 'bericht.pdf', path: 'artifacts/x/bericht.pdf', size: 12, error: null },
            { id: 'f2', name: 'kaputt.xlsx', path: null, size: null, error: 'HTTP 404' },
          ],
        }),
      ],
      '  Architektur-Chat  ',
    );

    expect(md.startsWith('# Architektur-Chat\n\n## Runde 1 – Du\n\nErste Frage')).toBe(true);
    expect(md).toContain('## Runde 1 – gemini-4-carbon\n\nErste Antwort');
    expect(md).toContain('## Runde 2 – gpt-6.3-astra\n\nTeiltext\n\n*(Abgebrochen)*');
    expect(md).toContain('## Runde 3 – claude-sonnet-5-5\n\nHalbfertig\n\n*(Pausiert: pause_turn)*');
    expect(md).toContain('## Runde 4 – Assistent\n\n> **Fehler:** Timeout');
    expect(md).toContain('*(Keine Antwort)*');
    expect(md).toContain('Erzeugte Dateien: bericht.pdf, kaputt.xlsx (Fehler: HTTP 404)');
    expect(md).not.toContain('Interner Denkprozess');
    expect(md.split('\n\n---\n\n')).toHaveLength(6);
  });

  it('formatiert die Options-Zusammenfassung für den Live-Chat', () => {
    expect(formatLiveChatOptionsSummary(0, 'high', null, false)).toBe('Denktiefe: high');
    expect(formatLiveChatOptionsSummary(2, 'medium', 'Cache (1h)', true)).toBe(
      '2 Datei(en) · Denktiefe: medium · Cache (1h) · Code-Ausführung',
    );
    expect(formatLiveChatOptionsSummary(1, 'low', 'Cache (5 Min.)', false)).toBe(
      '1 Datei(en) · Denktiefe: low · Cache (5 Min.)',
    );
  });

  it('wertet alle drei Schwellwerte für den Multi-Turn-Thinking-Hinweis exakt aus', () => {
    expect(evaluateLongChatWarning([])).toBeNull();
    expect(
      evaluateLongChatWarning(Array.from({ length: LONG_CHAT_TURN_THRESHOLD - 1 }, () => makeTurn())),
    ).toBeNull();

    const byTurns = evaluateLongChatWarning(
      Array.from({ length: LONG_CHAT_TURN_THRESHOLD }, () => makeTurn()),
    );
    expect(byTurns?.turns).toBe(LONG_CHAT_TURN_THRESHOLD);
    expect(formatLongChatStats(byTurns!)).toContain('6 Runden');

    const almostChars = 'x'.repeat(LONG_CHAT_CHAR_THRESHOLD - 1);
    expect(evaluateLongChatWarning([makeTurn({ prompt: almostChars, text: '' })])).toBeNull();
    const byChars = evaluateLongChatWarning([
      makeTurn({ prompt: 'x'.repeat(LONG_CHAT_CHAR_THRESHOLD), text: '' }),
    ]);
    expect(byChars?.chars).toBe(LONG_CHAT_CHAR_THRESHOLD);
    expect(formatLongChatStats(byChars!)).toContain('1 Runde');

    const underTokens = makeTurn({
      usage: { input: LONG_CHAT_INPUT_TOKEN_THRESHOLD - 1, cached: 0, thinking: 0, output: 1, tool: 0 },
    });
    expect(evaluateLongChatWarning([underTokens])).toBeNull();

    const atTokens = makeTurn({
      usage: { input: LONG_CHAT_INPUT_TOKEN_THRESHOLD, cached: 0, thinking: 0, output: 1, tool: 0 },
    });
    const cancelledFollowUp = makeTurn({
      finish: 'CANCELLED',
      usage: { input: 0, cached: 0, thinking: 0, output: 0, tool: 0 },
    });
    const byTokens = evaluateLongChatWarning([atTokens, cancelledFollowUp]);
    expect(byTokens?.lastInputTokens).toBe(LONG_CHAT_INPUT_TOKEN_THRESHOLD);
    expect(formatLongChatStats(byTokens!)).toContain('Eingabe-Token');
  });

  it('bestimmt die Bestätigungspflicht und -meldung für „Neuer Chat“', () => {
    const empty = { sessionId: null, turns: [] };
    const saved = { sessionId: 'live/1', turns: [makeTurn()] };
    const seed = { sessionId: null, turns: [makeTurn()] };

    expect(needsNewChatConfirmation(empty, '   ')).toBe(false);
    expect(needsNewChatConfirmation(saved, '')).toBe(false);
    expect(needsNewChatConfirmation(saved, 'Entwurf')).toBe(true);
    expect(needsNewChatConfirmation(seed, '')).toBe(true);
    expect(needsNewChatConfirmation(seed, 'Entwurf')).toBe(true);

    expect(newChatConfirmMessage(saved, 'Entwurf')).toContain('Entwurf');
    expect(newChatConfirmMessage(seed, '')).toContain('Vorbereiteten Chat');
    expect(newChatConfirmMessage(seed, 'Entwurf')).toContain('Entwurf und vorbereiteten Chat');
    expect(newChatConfirmMessage(saved, '')).toBe('');
  });

  it('übersetzt label_chosen-Events für Live-Chats', () => {
    expect(
      buildLiveChatLabelNotice({
        kind: 'label_chosen',
        name: 'live/1',
        previous_name: null,
        label: 'Kurztitel',
        generated: true,
        warning: null,
      }),
    ).toEqual({ kind: 'ok', text: 'Chat-Name aus dem ersten Prompt erzeugt: „Kurztitel“.' });

    expect(
      buildLiveChatLabelNotice({
        kind: 'label_chosen',
        name: 'live/1',
        previous_name: null,
        label: 'gemini-20261225-1000',
        generated: false,
        warning: 'Quota erreicht.',
      }),
    ).toEqual({
      kind: 'warn',
      text: 'Quota erreicht. Der Chat heißt „gemini-20261225-1000“.',
    });

    expect(
      buildLiveChatLabelNotice({
        kind: 'label_chosen',
        name: 'live/1',
        previous_name: null,
        label: 'Standard',
        generated: false,
        warning: null,
      }),
    ).toBeNull();
  });
});
