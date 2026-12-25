import type { JobEvent, RowFile } from './api';
import { formatInteger } from './format';
import type { StatusMessage } from './jobState';
import type { LiveChatSnapshot, LiveChatTurn } from './liveChatState';

export const LONG_CHAT_TURN_THRESHOLD = 6;
export const LONG_CHAT_CHAR_THRESHOLD = 25_000;
export const LONG_CHAT_INPUT_TOKEN_THRESHOLD = 50_000;

export interface LongChatWarningInfo {
  turns: number;
  chars: number;
  lastInputTokens: number | null;
}

const NEW_CHAT_CONFIRM_MESSAGES: Readonly<Record<string, string>> = {
  '00': '',
  '01': 'Vorbereiteten Chat verwerfen?',
  '10': 'Getippten Entwurf verwerfen?',
  '11': 'Entwurf und vorbereiteten Chat verwerfen?',
};

function hasDraftText(draftMessage: string): boolean {
  return draftMessage.trim().length > 0;
}

function hasUnsavedSeedTurns(snapshot: Pick<LiveChatSnapshot, 'sessionId' | 'turns'>): boolean {
  return !snapshot.sessionId && snapshot.turns.length > 0;
}

const TURN_FINISH_MARKERS: Readonly<Record<string, string>> = {
  CANCELLED: '*(Abgebrochen)*',
  PAUSE_TURN: '*(Pausiert: pause_turn)*',
};

function finishMarker(finish: string): string {
  return TURN_FINISH_MARKERS[finish] ?? '';
}

function errorBlock(error: string): string {
  return error ? `> **Fehler:** ${error}` : '';
}

function formatSingleTurnFile(file: RowFile): string {
  const label = file.name || file.id;
  return file.error ? `${label} (Fehler: ${file.error})` : label;
}

function formatTurnFiles(files: readonly RowFile[]): string {
  if (files.length === 0) return '';
  return `Erzeugte Dateien: ${files.map(formatSingleTurnFile).join(', ')}`;
}

function formatTurnAnswer(turn: LiveChatTurn): string {
  const parts = [
    turn.text.trimEnd(),
    formatTurnFiles(turn.files),
    finishMarker(turn.finish),
    errorBlock(turn.error),
  ].filter(Boolean);
  return parts.join('\n\n') || '*(Keine Antwort)*';
}

/** Formatiert die Kurzübersicht für die eingeklappte Optionsleiste im Live-Chat. */
export function formatLiveChatOptionsSummary(
  fileCount: number,
  effort: string,
  cacheActive: boolean,
  codeActive: boolean,
): string {
  const parts = [
    fileCount > 0 ? `${fileCount} Datei(en)` : '',
    `Denktiefe: ${effort}`,
    cacheActive ? 'Cache (1h)' : '',
    codeActive ? 'Code-Ausführung' : '',
  ].filter(Boolean);
  return parts.join(' · ');
}

function formatTranscriptTurn(turn: LiveChatTurn, index: number): string {
  const round = index + 1;
  const modelName = turn.model || 'Assistent';
  const prompt = turn.prompt.trim();
  const answer = formatTurnAnswer(turn);
  return `## Runde ${round} – Du\n\n${prompt}\n\n## Runde ${round} – ${modelName}\n\n${answer}`;
}

function prependTitle(body: string, title = ''): string {
  const trimmed = title.trim();
  return trimmed ? `# ${trimmed}\n\n${body}` : body;
}

/** Formatiert den gesamten Chat-Verlauf als flaches Markdown (ohne Denkprozess). */
export function formatLiveChatTranscript(turns: readonly LiveChatTurn[], title?: string): string {
  if (turns.length === 0) return '';
  return prependTitle(turns.map(formatTranscriptTurn).join('\n\n---\n\n'), title);
}

function turnInputTokens(turn: LiveChatTurn): number {
  return turn.usage?.input ?? 0;
}

function findLastInputTokens(turns: readonly LiveChatTurn[]): number | null {
  const match = [...turns].reverse().find((turn) => turnInputTokens(turn) > 0);
  return match ? turnInputTokens(match) : null;
}

function meetsLongChatThreshold(turns: number, chars: number, inputTokens: number): boolean {
  return [
    turns >= LONG_CHAT_TURN_THRESHOLD,
    chars >= LONG_CHAT_CHAR_THRESHOLD,
    inputTokens >= LONG_CHAT_INPUT_TOKEN_THRESHOLD,
  ].some(Boolean);
}

function totalTurnChars(turns: readonly LiveChatTurn[]): number {
  return turns.reduce((sum, turn) => sum + turn.prompt.length + turn.text.length, 0);
}

/** Prüft, ob ein Live-Chat einen Schwellwert für den Multi-Turn-Thinking-Hinweis erreicht. */
export function evaluateLongChatWarning(
  turns: readonly LiveChatTurn[],
): LongChatWarningInfo | null {
  if (turns.length === 0) return null;
  const chars = totalTurnChars(turns);
  const lastInputTokens = findLastInputTokens(turns);
  if (!meetsLongChatThreshold(turns.length, chars, lastInputTokens ?? 0)) return null;
  return { turns: turns.length, chars, lastInputTokens };
}

function formatRoundCount(turns: number): string {
  return turns === 1 ? '1 Runde' : `${formatInteger(turns)} Runden`;
}

function formatTokenStat(tokens: number | null): string {
  return tokens === null ? '' : `zuletzt ${formatInteger(tokens)} Eingabe-Token`;
}

/** Formatiert die Kennzahlen für das Hinweisbanner bei langen Live-Chats. */
export function formatLongChatStats(info: LongChatWarningInfo): string {
  return [
    formatRoundCount(info.turns),
    `ca. ${formatInteger(info.chars)} Zeichen`,
    formatTokenStat(info.lastInputTokens),
  ]
    .filter(Boolean)
    .join(' · ');
}

/** Gibt `true` zurück, wenn „Neuer Chat“ einen Entwurf oder vorbereiteten Chat verwerfen würde. */
export function needsNewChatConfirmation(
  snapshot: Pick<LiveChatSnapshot, 'sessionId' | 'turns'>,
  draftMessage: string,
): boolean {
  return hasDraftText(draftMessage) || hasUnsavedSeedTurns(snapshot);
}

/** Liefert den passenden Bestätigungstext für „Neuer Chat“. */
export function newChatConfirmMessage(
  snapshot: Pick<LiveChatSnapshot, 'sessionId' | 'turns'>,
  draftMessage: string,
): string {
  const key = `${Number(hasDraftText(draftMessage))}${Number(hasUnsavedSeedTurns(snapshot))}`;
  return NEW_CHAT_CONFIRM_MESSAGES[key];
}

/** Übersetzt ein `label_chosen`-Event eines Live-Chats in eine kompakte UI-Meldung. */
export function buildLiveChatLabelNotice(
  event: Extract<JobEvent, { kind: 'label_chosen' }>,
): StatusMessage | null {
  if (event.warning) {
    return {
      kind: 'warn',
      text: `${event.warning} Der Chat heißt „${event.label}“.`,
    };
  }
  if (event.generated) {
    return {
      kind: 'ok',
      text: `Chat-Name aus dem ersten Prompt erzeugt: „${event.label}“.`,
    };
  }
  return null;
}
