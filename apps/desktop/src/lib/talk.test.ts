import { describe, expect, it } from 'vitest';
import { TALK_NEW, isUnfinishedConversation, splitPrompts, unfinishedConversations } from './talk';

function makeConversation(rounds: [string, string][], newPrompt: string, includeNewMark = true): string {
  const lines = [
    'Einleitung',
    '',
    '[Bisheriger Gesprächsverlauf]',
  ];
  rounds.forEach(([prompt, answer], idx) => {
    const round = idx + 1;
    lines.push('', `[Runde ${round}: Mein Prompt]`, prompt, '', `[Runde ${round}: Deine Antwort dazu]`, answer);
  });
  lines.push('', '[Ende des bisherigen Gesprächsverlaufs]');
  if (includeNewMark) {
    lines.push('', TALK_NEW, newPrompt);
  } else if (newPrompt) {
    lines.push('', newPrompt);
  }
  return lines.join('\n');
}

describe('talk', () => {
  it('teilt Prompts an --- und ignoriert leere Abschnitte', () => {
    expect(splitPrompts('')).toEqual([]);
    expect(splitPrompts('   \n---\n  ')).toEqual([]);
    expect(splitPrompts('  Eins  \n---\n\n---\nZwei\n  ---  \nDrei')).toEqual([
      'Eins',
      'Zwei',
      'Drei',
    ]);
  });

  it('erkennt abgeschlossene und unvollständige Gespräche', () => {
    expect(isUnfinishedConversation('Normaler Prompt ohne Verlauf')).toBe(false);
    expect(isUnfinishedConversation(makeConversation([['A', 'B']], 'Neue Nachfrage'))).toBe(false);
    expect(
      isUnfinishedConversation(
        makeConversation(
          [
            ['A', 'B'],
            ['C', 'D'],
          ],
          'Dritte Frage',
        ),
      ),
    ).toBe(false);
    expect(isUnfinishedConversation(makeConversation([['A', 'B']], 'Nachfrage ohne Marke', false))).toBe(
      false,
    );

    expect(isUnfinishedConversation(makeConversation([['A', 'B']], ''))).toBe(true);
    expect(isUnfinishedConversation(makeConversation([['A', 'B']], '   \n\t  '))).toBe(true);
    expect(isUnfinishedConversation(makeConversation([['A', 'B']], '', false))).toBe(true);
  });

  it('behandelt beschädigte, falsch geordnete oder escapte Marken als normalen Prompt', () => {
    const missingEnd = makeConversation([['A', 'B']], '').replace(
      '[Ende des bisherigen Gesprächsverlaufs]',
      '',
    );
    expect(isUnfinishedConversation(missingEnd)).toBe(false);

    const wrongOrder = [
      '[Bisheriger Gesprächsverlauf]',
      '[Runde 1: Deine Antwort dazu]',
      'Antwort zuerst',
      '[Ende des bisherigen Gesprächsverlaufs]',
      TALK_NEW,
    ].join('\n');
    expect(isUnfinishedConversation(wrongOrder)).toBe(false);

    const extraMarkAfterEnd = [
      makeConversation([['A', 'B']], '', false),
      '[Runde 2: Mein Prompt]',
      'Komische Struktur',
    ].join('\n');
    expect(isUnfinishedConversation(extraMarkAfterEnd)).toBe(false);

    const escaped = [
      '\\[Bisheriger Gesprächsverlauf]',
      '\\[Runde 1: Mein Prompt]',
      'Text',
      '\\[Runde 1: Deine Antwort dazu]',
      'Antwort',
      '\\[Ende des bisherigen Gesprächsverlaufs]',
      '\\[Mein neuer Prompt]',
    ].join('\n');
    expect(isUnfinishedConversation(escaped)).toBe(false);
  });

  it('liefert 1-basierte Indizes aller unvollständigen Gesprächs-Prompts', () => {
    const prompts = [
      'Erster normaler Prompt',
      makeConversation([['A', 'B']], '  '),
      makeConversation([['C', 'D']], 'Fertig'),
      makeConversation([['E', 'F']], '', false),
    ];
    expect(unfinishedConversations(prompts)).toEqual([2, 4]);
    expect(unfinishedConversations(['Nur Text'])).toEqual([]);
  });
});
