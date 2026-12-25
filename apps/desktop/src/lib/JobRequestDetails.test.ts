import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import JobRequestDetails from './JobRequestDetails.svelte';
import { conversationText } from './talk';
import { makeJobEntry } from '../test/tauriMock';

describe('JobRequestDetails', () => {
  it('startet eingeklappt, zeigt Zusammenfassung und klappt nummerierte Dateien, Systemanweisung und sortierte Prompts auf', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const continuedPrompt = conversationText(
      [
        ['Alte Frage 1', 'Alte Antwort 1'],
        ['Alte Frage 2', 'Alte Antwort 2'],
      ],
      'Neue Nachfrage',
    );
    const job = makeJobEntry({
      name: 'batches/req-1',
      files: ['bericht.pdf', 'daten.csv'],
      system: 'Antworte immer auf Deutsch.',
      prompts: {
        'prompt-10': 'Zehnte Frage',
        'prompt-2': continuedPrompt,
        'prompt-1': 'Erste Frage',
      },
      rows: [],
    });

    const { container } = render(JobRequestDetails, { job });
    const details = container.querySelector('details')!;
    expect(details.open).toBe(false);
    expect(
      screen.getByText('2 Dateien · mit Systemanweisung · 3 Prompts'),
    ).toBeInTheDocument();

    await user.click(details.querySelector('summary')!);
    expect(details.open).toBe(true);
    expect(container.textContent?.replace(/\s+/g, ' ')).toContain(
      'Dateien (Reihenfolge in jeder Anfrage): 1. bericht.pdf, 2. daten.csv',
    );
    expect(screen.getByText('Antworte immer auf Deutsch.')).toBeInTheDocument();
    expect(
      screen.getByText(
        /Setzt ein früheres Gespräch fort: Der Prompt enthält den Verlauf von 2 Runde\(n\) vor dem neuen Prompt\./,
      ),
    ).toBeInTheDocument();

    const titles = Array.from(container.querySelectorAll('.request-section-title')).map((el) =>
      el.textContent?.trim(),
    );
    expect(titles).toEqual(['Systemanweisung', 'prompt-1', 'prompt-2', 'prompt-10']);

    await user.click(screen.getByRole('button', { name: 'Systemanweisung kopieren' }));
    expect(writeText).toHaveBeenLastCalledWith('Antworte immer auf Deutsch.');
    await user.click(screen.getByRole('button', { name: 'Prompt prompt-10 kopieren' }));
    expect(writeText).toHaveBeenLastCalledWith('Zehnte Frage');
  });

  it('behandelt leere Dateien, fehlende Systemanweisung, fehlende Prompts und klappt beim Jobwechsel ein', async () => {
    const user = userEvent.setup();
    const { container, rerender } = render(JobRequestDetails, {
      job: makeJobEntry({
        name: 'batches/empty-1',
        files: [],
        system: '   ',
        prompts: {},
        rows: [],
      }),
    });

    expect(
      screen.getByText('0 Dateien · ohne Systemanweisung · 0 Prompts'),
    ).toBeInTheDocument();

    const details = container.querySelector('details')!;
    await user.click(details.querySelector('summary')!);
    expect(container.textContent?.replace(/\s+/g, ' ')).toContain(
      'Dateien (Reihenfolge in jeder Anfrage): keine',
    );
    expect(screen.getByText('Keine Systemanweisung.')).toBeInTheDocument();
    expect(screen.getByText('Keine Prompts hinterlegt.')).toBeInTheDocument();

    await rerender({
      job: makeJobEntry({
        name: 'batches/empty-2',
        files: ['einzeln.pdf'],
        system: 'System',
        prompts: { 'prompt-1': 'Frage' },
        rows: [],
      }),
    });
    expect(details.open).toBe(false);
    expect(
      screen.getByText('1 Datei · mit Systemanweisung · 1 Prompt'),
    ).toBeInTheDocument();
  });
});
