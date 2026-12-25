/**
 * Gesprächsverlauf-Erkennung, -Formatierung und Prompt-Sortierung im Frontend.
 *
 * Spiegelt `crates/aibui-core/src/talk.rs`, `naming.rs::parse_conversation`
 * und `records.rs::prompt_key_number`, damit Anzeige, Kopieren und Vorab-
 * Prüfungen konsistent mit dem Rust-Core arbeiten.
 */
export const TALK_INTRO =
  'Unten steht der bisherige Verlauf unseres Gesprächs: meine früheren Prompts und deine Antworten dazu. Setze das Gespräch fort und beantworte meinen neuen Prompt am Ende. Der Verlauf ist nur Kontext, arbeite ihn nicht noch einmal ab.';
export const TALK_BEGIN = '[Bisheriger Gesprächsverlauf]';
export const TALK_END = '[Ende des bisherigen Gesprächsverlaufs]';
export const TALK_NEW = '[Mein neuer Prompt]';

export type ConversationTurn = [prompt: string, answer: string];

export interface ParsedConversation {
  turns: ConversationTurn[];
  ownPrompt: string;
}

const TALK_MARK_RE =
  /^[^\S\n]*\[(?:(?<begin>Bisheriger Gesprächsverlauf)|(?<mine>Runde \d+: Mein Prompt)|(?<yours>Runde \d+: Deine Antwort dazu)|(?<end>Ende des bisherigen Gesprächsverlaufs)|(?<new>Mein neuer Prompt))\][^\S\n]*$/gm;

const PROMPT_SEPARATOR_RE = /^\s*---\s*$/m;
const TALK_SAFE_SEP_RE = /^[^\S\n]*---[^\S\n]*$/gm;
const DIGITS_RE = /^\d+$/;

type TalkMarkKind = 'begin' | 'mine' | 'yours' | 'end' | 'new';

const MARK_KINDS: readonly TalkMarkKind[] = ['begin', 'mine', 'yours', 'end', 'new'];

const EXPECTED_NEXT: Readonly<Record<TalkMarkKind, readonly TalkMarkKind[]>> = {
  begin: ['mine'],
  mine: ['yours'],
  yours: ['mine', 'end'],
  end: [],
  new: [],
};

interface TalkMark {
  kind: TalkMarkKind;
  start: number;
  end: number;
}

interface ParsedConversationEnd {
  turns: ConversationTurn[];
  endPos: number;
  nextIdx: number;
}

interface TurnReadState {
  turns: ConversationTurn[];
  prompt: string;
  state: TalkMarkKind;
  pos: number;
}

/** Formatierung der Prompt-Marke einer Runde (1-basiert). */
export function talkMine(round: number): string {
  return `[Runde ${round}: Mein Prompt]`;
}

/** Formatierung der Antwort-Marke einer Runde (1-basiert). */
export function talkYours(round: number): string {
  return `[Runde ${round}: Deine Antwort dazu]`;
}

function detectMarkKind(groups: Record<string, string | undefined> | undefined): TalkMarkKind | null {
  if (!groups) return null;
  return MARK_KINDS.find((kind) => groups[kind] !== undefined) ?? null;
}

function collectTalkMarks(text: string): TalkMark[] {
  const marks: TalkMark[] = [];
  for (const match of text.matchAll(TALK_MARK_RE)) {
    const kind = detectMarkKind(match.groups);
    if (kind && match.index !== undefined) {
      marks.push({ kind, start: match.index, end: match.index + match[0].length });
    }
  }
  return marks;
}

function advanceTurnState(current: TurnReadState, text: string, mark: TalkMark): void {
  const chunk = text.slice(current.pos, mark.start).trim();
  if (current.state === 'mine') {
    current.prompt = chunk;
  } else if (current.state === 'yours') {
    current.turns.push([current.prompt, chunk]);
    current.prompt = '';
  }
  current.state = mark.kind;
  current.pos = mark.end;
}

function readConversationTurns(
  text: string,
  marks: readonly TalkMark[],
): ParsedConversationEnd | null {
  const current: TurnReadState = { turns: [], prompt: '', state: 'begin', pos: marks[0].end };
  for (let idx = 1; idx < marks.length; idx += 1) {
    const mark = marks[idx];
    if (!EXPECTED_NEXT[current.state].includes(mark.kind)) {
      return null;
    }
    advanceTurnState(current, text, mark);
    if (mark.kind === 'end') {
      return { turns: current.turns, endPos: current.pos, nextIdx: idx + 1 };
    }
  }
  return null;
}

/** Teilt den Prompt-Editor-Text an Zeilen, die nur `---` enthalten. */
export function splitPrompts(promptsText: string): string[] {
  return promptsText
    .split(PROMPT_SEPARATOR_RE)
    .map((part) => part.trim())
    .filter(Boolean);
}

/**
 * Liest einen vorangestellten Gesprächsverlauf aus einem Prompt wieder aus.
 *
 * Bei normalem Text oder beschädigter Struktur gilt der gesamte Text
 * unverändert als eigener neuer Prompt.
 */
export function parseConversation(text: string): ParsedConversation {
  const marks = collectTalkMarks(text);
  const beginIdx = marks.findIndex((mark) => mark.kind === 'begin');
  if (beginIdx === -1) return { turns: [], ownPrompt: text };

  const slice = marks.slice(beginIdx);
  const parsed = readConversationTurns(text, slice);
  if (!parsed) return { turns: [], ownPrompt: text };

  const following = slice[parsed.nextIdx];
  if (!following) {
    return { turns: parsed.turns, ownPrompt: text.slice(parsed.endPos).trim() };
  }
  if (following.kind === 'new') {
    return { turns: parsed.turns, ownPrompt: text.slice(following.end).trim() };
  }
  return { turns: [], ownPrompt: text };
}

/** Bereitet Text für einen eingebetteten Gesprächsverlauf vor (idempotent). */
export function talkSafe(text: string): string {
  const withoutSep = text.trim().replace(TALK_SAFE_SEP_RE, '***');
  return withoutSep.replace(TALK_MARK_RE, (match) => `\\${match.trim()}`);
}

function appendRoundLines(
  lines: string[],
  [prompt, answer]: ConversationTurn,
  round: number,
): void {
  lines.push('', talkMine(round), talkSafe(prompt), '', talkYours(round), talkSafe(answer));
}

/** Formatiert frühere Runden `(Prompt, Antwort)` plus optionalen neuen Prompt. */
export function conversationText(turns: readonly ConversationTurn[], newPrompt = ''): string {
  const lines: string[] = [TALK_INTRO, '', TALK_BEGIN];
  turns.forEach((turn, idx) => appendRoundLines(lines, turn, idx + 1));
  lines.push('', TALK_END, '', TALK_NEW, newPrompt);
  return lines.join('\n');
}

/**
 * Bildet den Gesprächsverlauf einer Ergebniszeile als `(Prompt, Antwort)`-Liste.
 *
 * Ein bereits vorangestellter Verlauf wird flach davor eingereiht statt
 * verschachtelt. Bei leerer Antwort wird `null` zurückgegeben.
 */
export function rowHistoryTurns(
  prompt: string,
  answer: string,
  fallbackPrompt = '',
): ConversationTurn[] | null {
  if (!answer.trim()) return null;
  const effectivePrompt = prompt || fallbackPrompt;
  const { turns, ownPrompt } = parseConversation(effectivePrompt);
  if (turns.length === 0) {
    return [[effectivePrompt, answer]];
  }
  return [...turns, [ownPrompt, answer]];
}

/** Kurze einzeilige Prompt-Vorschau; bei fortgesetzten Gesprächen mit `↪ ` vor dem neuen Teil. */
export function shortPrompt(prompt: string, maxChars = 90): string {
  const { turns, ownPrompt } = parseConversation(prompt);
  const source = turns.length > 0 ? ownPrompt : prompt;
  const normalized = source.replace(/\s+/g, ' ').trim();
  const chars = Array.from(normalized);
  const preview = chars.length > maxChars ? `${chars.slice(0, maxChars).join('')}…` : normalized;
  return turns.length > 0 ? `↪ ${preview}` : preview;
}

/** Extrahiert die Nummer am Ende eines Prompt-Schlüssels (`prompt-12` → `12`, sonst `0`). */
export function promptKeyNumber(key: string): number {
  const dashIdx = key.lastIndexOf('-');
  const suffix = dashIdx === -1 ? key : key.slice(dashIdx + 1);
  return DIGITS_RE.test(suffix) ? Number(suffix) : 0;
}

/** Sortiert Prompt-Einträge numerisch (`prompt-1`, `prompt-2`, …, `prompt-10`). */
export function orderedPromptEntries(prompts: Record<string, string>): [string, string][] {
  return Object.entries(prompts).sort(
    ([a], [b]) => promptKeyNumber(a) - promptKeyNumber(b) || a.localeCompare(b),
  );
}

/** Prüft, ob ein Prompt einen gültigen Gesprächsverlauf ohne neuen Prompt-Text enthält. */
export function isUnfinishedConversation(prompt: string): boolean {
  const { turns, ownPrompt } = parseConversation(prompt);
  return turns.length > 0 && ownPrompt.length === 0;
}

/** Liefert die 1-basierten Nummern aller Prompts mit Verlauf, aber fehlendem neuen Prompt. */
export function unfinishedConversations(prompts: readonly string[]): number[] {
  const unfinished: number[] = [];
  for (let idx = 0; idx < prompts.length; idx += 1) {
    if (isUnfinishedConversation(prompts[idx])) {
      unfinished.push(idx + 1);
    }
  }
  return unfinished;
}
