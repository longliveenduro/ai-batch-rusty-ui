import { describe, expect, it } from 'vitest';
import {
  TALK_BEGIN,
  TALK_END,
  TALK_NEW,
  conversationText,
  isUnfinishedConversation,
  orderedPromptEntries,
  parseConversation,
  promptKeyNumber,
  rowHistoryTurns,
  shortPrompt,
  splitPrompts,
  talkSafe,
  unfinishedConversations,
} from './talk';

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

  it('parst gültige und beschädigte Gesprächsverläufe konsistent zum Rust-Core', () => {
    const withNew = makeConversation(
      [
        ['Frage 1', 'Antwort 1'],
        ['Frage 2', 'Antwort 2'],
      ],
      'Neue Frage',
    );
    expect(parseConversation(withNew)).toEqual({
      turns: [
        ['Frage 1', 'Antwort 1'],
        ['Frage 2', 'Antwort 2'],
      ],
      ownPrompt: 'Neue Frage',
    });

    const withoutNew = makeConversation([['Frage 1', 'Antwort 1']], 'Direkte Nachfrage', false);
    expect(parseConversation(withoutNew)).toEqual({
      turns: [['Frage 1', 'Antwort 1']],
      ownPrompt: 'Direkte Nachfrage',
    });

    const plain = 'Einfacher Prompt ohne Gespräch';
    expect(parseConversation(plain)).toEqual({ turns: [], ownPrompt: plain });

    const broken = withNew.replace(TALK_END, '');
    expect(parseConversation(broken)).toEqual({ turns: [], ownPrompt: broken });
  });

  it('maskiert Trennlinien und Marken idempotent und erzeugt Roundtrip-Verlaufstext', () => {
    const raw = '  ---  \nText\n  [Mein neuer Prompt]  \n[Runde 2: Mein Prompt]';
    const once = talkSafe(raw);
    expect(once).toContain('***');
    expect(once).not.toContain('\n---\n');
    expect(once).toContain('\\[Mein neuer Prompt]');
    expect(once).toContain('\\[Runde 2: Mein Prompt]');
    expect(talkSafe(once)).toBe(once);

    const turns: [string, string][] = [['Erste Frage', 'Erste Antwort']];
    const formatted = conversationText(turns, 'Zweite Frage');
    expect(formatted).toContain(TALK_BEGIN);
    expect(formatted).toContain(TALK_END);
    expect(formatted).toContain(TALK_NEW);
    expect(parseConversation(formatted)).toEqual({
      turns,
      ownPrompt: 'Zweite Frage',
    });
  });

  it('flacht fortgesetzte Gesprächsverläufe in rowHistoryTurns ab und behandelt Fallback/Leerantwort', () => {
    expect(rowHistoryTurns('Frage', '   ')).toBeNull();
    expect(rowHistoryTurns('Erste Frage', 'Erste Antwort')).toEqual([
      ['Erste Frage', 'Erste Antwort'],
    ]);
    expect(rowHistoryTurns('', 'Antwort', 'Fallback-Frage')).toEqual([
      ['Fallback-Frage', 'Antwort'],
    ]);

    const round2Prompt = conversationText([['Frage 1', 'Antwort 1']], 'Frage 2');
    expect(rowHistoryTurns(round2Prompt, 'Antwort 2')).toEqual([
      ['Frage 1', 'Antwort 1'],
      ['Frage 2', 'Antwort 2'],
    ]);
  });

  it('kürzt shortPrompt Unicode-sicher, glättet Whitespace und markiert Fortsetzungen mit ↪', () => {
    expect(shortPrompt('Kurze Frage')).toBe('Kurze Frage');
    expect(shortPrompt('  Erste   Zeile\n\nZweite  ')).toBe('Erste Zeile Zweite');
    expect(shortPrompt('ä'.repeat(12), 5)).toBe('äääää…');

    const continued = conversationText([['Alt', 'Alt-Antwort']], '  Neue   Nachfrage  ');
    expect(shortPrompt(continued, 50)).toBe('↪ Neue Nachfrage');
    expect(shortPrompt(continued, 4)).toBe('↪ Neue…');
  });

  it('sortiert Prompt-Schlüssel numerisch wie im Rust-Core', () => {
    expect(promptKeyNumber('prompt-1')).toBe(1);
    expect(promptKeyNumber('prompt-12')).toBe(12);
    expect(promptKeyNumber('42')).toBe(42);
    expect(promptKeyNumber('sonderfall')).toBe(0);
    expect(promptKeyNumber('prompt-abc')).toBe(0);
    expect(promptKeyNumber('prompt-')).toBe(0);

    expect(
      orderedPromptEntries({
        'prompt-10': 'Zehn',
        'prompt-2': 'Zwei',
        'sonderfall': 'Null',
        'prompt-1': 'Eins',
      }),
    ).toEqual([
      ['sonderfall', 'Null'],
      ['prompt-1', 'Eins'],
      ['prompt-2', 'Zwei'],
      ['prompt-10', 'Zehn'],
    ]);
  });
});
