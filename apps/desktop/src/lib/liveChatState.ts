import type {
  JobEntry,
  JobRow,
  LiveChatEvent,
  LiveChatSeed,
  LiveChatSeedTurn,
  RowFile,
} from './api';
import { formatJobError } from './status';

export interface LiveChatTurn {
  key: string;
  prompt: string;
  text: string;
  thinking: string;
  model: string;
  finish: string;
  usage: JobRow['usage'] | null;
  error: string;
  secs: number | null;
  files: RowFile[];
  streaming: boolean;
}

export interface LiveChatSnapshot {
  sessionId: string | null;
  turns: LiveChatTurn[];
  streaming: boolean;
  progress: string;
  notice: { kind: 'ok' | 'warn' | 'err'; text: string } | null;
}

export function emptyLiveChatSnapshot(): LiveChatSnapshot {
  return { sessionId: null, turns: [], streaming: false, progress: '', notice: null };
}

export function turnFromJobRow(row: JobRow): LiveChatTurn {
  return {
    key: row.key,
    prompt: row.prompt,
    text: row.text,
    thinking: row.thinking ?? '',
    model: row.model,
    finish: row.finish,
    usage: row.usage,
    error: formatJobError(row.error),
    secs: row.secs,
    files: row.files ?? [],
    streaming: false,
  };
}

export function turnsFromJob(job: JobEntry): LiveChatTurn[] {
  return job.rows.map(turnFromJobRow);
}

export function turnsFromSeed(seed: LiveChatSeed): LiveChatTurn[] {
  return seed.turns.map((turn, idx) => ({
    key: `prompt-${idx + 1}`,
    prompt: turn.prompt,
    text: turn.text,
    thinking: turn.thinking ?? '',
    model: turn.model,
    finish: 'STOP',
    usage: null,
    error: '',
    secs: null,
    files: [],
    streaming: false,
  }));
}

export function toSeedTurns(turns: readonly LiveChatTurn[]): LiveChatSeedTurn[] {
  return turns.map((turn) => ({
    prompt: turn.prompt,
    text: turn.text,
    thinking: turn.thinking || null,
    model: turn.model,
  }));
}

export function createPendingTurn(key: string, prompt: string, model: string): LiveChatTurn {
  return {
    key,
    prompt,
    text: '',
    thinking: '',
    model,
    finish: '',
    usage: null,
    error: '',
    secs: null,
    files: [],
    streaming: true,
  };
}

export function startPendingTurn(
  snapshot: LiveChatSnapshot,
  pendingKey: string,
  prompt: string,
  model: string,
): LiveChatSnapshot {
  return {
    ...snapshot,
    streaming: true,
    progress: '',
    notice: null,
    turns: [...snapshot.turns, createPendingTurn(pendingKey, prompt, model)],
  };
}

export function startRetryTurn(
  snapshot: LiveChatSnapshot,
  rowKey: string,
  model: string,
): LiveChatSnapshot {
  return {
    ...snapshot,
    streaming: true,
    progress: '',
    notice: null,
    turns: updateTurn(snapshot.turns, rowKey, (turn) => ({
      ...turn,
      text: '',
      thinking: '',
      model,
      finish: '',
      usage: null,
      error: '',
      secs: null,
      files: [],
      streaming: true,
    })),
  };
}

export function canRetryTurn(snapshot: LiveChatSnapshot, turnIndex: number): boolean {
  if (!snapshot.sessionId || snapshot.streaming) return false;
  if (turnIndex !== snapshot.turns.length - 1) return false;
  const turn = snapshot.turns[turnIndex];
  return Boolean(turn && turn.prompt.trim().length > 0);
}

export function bindStartedTurn(
  snapshot: LiveChatSnapshot,
  pendingKey: string,
  sessionId: string,
  rowKey: string,
): LiveChatSnapshot {
  return {
    ...snapshot,
    sessionId,
    turns: updateTurn(snapshot.turns, pendingKey, (turn) => ({ ...turn, key: rowKey })),
  };
}

export function failPendingTurn(
  snapshot: LiveChatSnapshot,
  pendingKey: string,
  message: string,
): LiveChatSnapshot {
  return {
    ...snapshot,
    streaming: false,
    turns: snapshot.turns.filter((turn) => turn.key !== pendingKey),
    notice: { kind: 'err', text: message },
  };
}

function updateTurn(
  turns: LiveChatTurn[],
  rowKey: string,
  updater: (turn: LiveChatTurn) => LiveChatTurn,
): LiveChatTurn[] {
  return turns.map((turn) => (turn.key === rowKey ? updater(turn) : turn));
}

export function replaceTurnFile(
  snapshot: LiveChatSnapshot,
  rowKey: string,
  updated: RowFile,
): LiveChatSnapshot {
  return {
    ...snapshot,
    turns: updateTurn(snapshot.turns, rowKey, (turn) => ({
      ...turn,
      files: turn.files.map((item) => (item.id === updated.id ? updated : item)),
    })),
  };
}

function finalizeTurn(row: JobRow, fallbackError = ''): LiveChatTurn {
  const base = turnFromJobRow(row);
  return { ...base, error: fallbackError || base.error, streaming: false };
}

function applyTerminalEvent(
  snapshot: LiveChatSnapshot,
  rowKey: string,
  row: JobRow,
  notice: LiveChatSnapshot['notice'],
  fallbackError = '',
): LiveChatSnapshot {
  const nextTurn = finalizeTurn(row, fallbackError);
  const exists = snapshot.turns.some((t) => t.key === rowKey);
  const turns = exists
    ? updateTurn(snapshot.turns, rowKey, () => nextTurn)
    : [...snapshot.turns, nextTurn];
  return { ...snapshot, turns, streaming: false, progress: '', notice };
}

const CANCELLED_NOTICE: LiveChatSnapshot['notice'] = {
  kind: 'warn',
  text: 'Antwort abgebrochen – bisheriger Stand wurde gespeichert. Du kannst weiterschreiben.',
};

const PAUSE_TURN_NOTICE: LiveChatSnapshot['notice'] = {
  kind: 'warn',
  text: 'Claude hat nach dem Fortsetzungslimit pausiert (pause_turn) – der Sandbox-Container bleibt erhalten. Du kannst einfach weiterschreiben.',
};

function completedNotice(row: JobRow): LiveChatSnapshot['notice'] {
  return row.finish === 'PAUSE_TURN' ? PAUSE_TURN_NOTICE : null;
}

type EventReducer<K extends LiveChatEvent['kind']> = (
  snapshot: LiveChatSnapshot,
  event: Extract<LiveChatEvent, { kind: K }>,
) => LiveChatSnapshot;

const EVENT_REDUCERS: { [K in LiveChatEvent['kind']]: EventReducer<K> } = {
  progress: (s, ev) => ({ ...s, progress: ev.step }),
  thinking_delta: (s, ev) => ({
    ...s,
    turns: updateTurn(s.turns, ev.row_key, (t) => ({ ...t, thinking: t.thinking + ev.text })),
  }),
  text_delta: (s, ev) => ({
    ...s,
    turns: updateTurn(s.turns, ev.row_key, (t) => ({ ...t, text: t.text + ev.text })),
  }),
  completed: (s, ev) => applyTerminalEvent(s, ev.row_key, ev.row, completedNotice(ev.row)),
  cancelled: (s, ev) => applyTerminalEvent(s, ev.row_key, ev.row, CANCELLED_NOTICE),
  failed: (s, ev) =>
    applyTerminalEvent(s, ev.row_key, ev.row, { kind: 'err', text: ev.message }, ev.message),
};

export function applyLiveChatEvent(
  snapshot: LiveChatSnapshot,
  event: LiveChatEvent,
): LiveChatSnapshot {
  if (!snapshot.sessionId || event.session_id !== snapshot.sessionId) {
    return snapshot;
  }
  const reducer = EVENT_REDUCERS[event.kind] as EventReducer<typeof event.kind>;
  return reducer(snapshot, event);
}

export function replayLiveChatEvents(
  snapshot: LiveChatSnapshot,
  events: readonly LiveChatEvent[],
): LiveChatSnapshot {
  return events.reduce(applyLiveChatEvent, snapshot);
}

export function canSendLiveChat(
  ready: boolean,
  keyConfigured: boolean,
  fileProblemCount: number,
  prompt: string,
  streaming: boolean,
): boolean {
  return ready && keyConfigured && fileProblemCount === 0 && prompt.trim().length > 0 && !streaming;
}

export function isLiveChatSubmitShortcut(
  event: Pick<KeyboardEvent, 'key' | 'ctrlKey' | 'metaKey'>,
): boolean {
  return event.key === 'Enter' && (event.ctrlKey || event.metaKey);
}
