/**
 * Gesprächsverlauf-Erkennung und Prompt-Trennung im Frontend.
 *
 * Spiegelt `crates/aibui-core/src/talk.rs` und `naming.rs::parse_conversation`,
 * damit der Start-Button bereits vor dem IPC-Aufruf gesperrt werden kann.
 */
export const TALK_NEW = '[Mein neuer Prompt]';

const TALK_MARK_RE =
  /^[^\S\n]*\[(?:(?<begin>Bisheriger Gesprächsverlauf)|(?<mine>Runde \d+: Mein Prompt)|(?<yours>Runde \d+: Deine Antwort dazu)|(?<end>Ende des bisherigen Gesprächsverlaufs)|(?<new>Mein neuer Prompt))\][^\S\n]*$/gm;

const PROMPT_SEPARATOR_RE = /^\s*---\s*$/m;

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
  end: number;
}

interface ParsedConversationEnd {
  endPos: number;
  nextIdx: number;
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
      marks.push({ kind, end: match.index + match[0].length });
    }
  }
  return marks;
}

function findConversationEnd(marks: readonly TalkMark[]): ParsedConversationEnd | null {
  let state: TalkMarkKind = 'begin';
  for (let idx = 1; idx < marks.length; idx += 1) {
    const mark = marks[idx];
    if (!EXPECTED_NEXT[state].includes(mark.kind)) {
      return null;
    }
    if (mark.kind === 'end') {
      return { endPos: mark.end, nextIdx: idx + 1 };
    }
    state = mark.kind;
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

/** Prüft, ob ein Prompt einen gültigen Gesprächsverlauf ohne neuen Prompt-Text enthält. */
export function isUnfinishedConversation(prompt: string): boolean {
  const marks = collectTalkMarks(prompt);
  const beginIdx = marks.findIndex((mark) => mark.kind === 'begin');
  if (beginIdx === -1) return false;

  const slice = marks.slice(beginIdx);
  const parsed = findConversationEnd(slice);
  if (!parsed) return false;

  const following = slice[parsed.nextIdx];
  if (!following) {
    return prompt.slice(parsed.endPos).trim().length === 0;
  }
  if (following.kind === 'new') {
    return prompt.slice(following.end).trim().length === 0;
  }
  return false;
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
