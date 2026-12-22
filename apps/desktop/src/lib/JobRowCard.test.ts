import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { JobRow } from './api';
import JobRowCard from './JobRowCard.svelte';

function makeRow(overrides: Partial<JobRow> = {}): JobRow {
  return {
    key: 'prompt-1',
    prompt: 'Beispielfrage',
    text: 'Beispielantwort',
    model: 'gemini-4-carbon',
    finish: 'STOP',
    finish_notice: null,
    usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0 },
    error: null,
    secs: null,
    files: [],
    ...overrides,
  };
}

describe('JobRowCard', () => {
  it('rendert Markdown, Zeilenfehler (Objekt/String/JSON), Artefakte und Leer-Hinweis', async () => {
    const { container, rerender } = render(JobRowCard, {
      row: makeRow({ text: '**Fett** und Antwort' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    expect(screen.getByText('prompt-1')).toBeInTheDocument();
    expect(screen.getByText('Fett').tagName).toBe('STRONG');
    expect(screen.queryByText('(Kein Textinhalt in dieser Zeile)')).not.toBeInTheDocument();

    // Objekt-Fehler mit message ohne Text
    await rerender({
      row: makeRow({ text: '', error: { message: 'Interaktion 404' } }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(screen.getByText('Interaktion 404').closest('.notice')).toHaveClass('err');
    expect(screen.queryByText('(Kein Textinhalt in dieser Zeile)')).not.toBeInTheDocument();

    // String-Fehler mit Teiltext
    await rerender({
      row: makeRow({ text: 'Teiltext', error: 'Zeitüberschreitung' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(screen.getByText('Teiltext')).toBeInTheDocument();
    expect(screen.getByText('Zeitüberschreitung').closest('.notice')).toHaveClass('err');

    // JSON-Fallback-Fehler mit Artefakten (mit und ohne Größe / Dateiname)
    await rerender({
      row: makeRow({
        text: '',
        error: { code: 500, detail: 'Partial' },
        files: [
          { id: 'f-1', name: 'chart.png', path: null, size: 1536, error: null },
          { id: 'f-2', name: null, path: null, size: null, error: null },
        ],
      }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(screen.getByText('{"code":500,"detail":"Partial"}').closest('.notice')).toHaveClass(
      'err',
    );
    expect(screen.getByText('chart.png')).toBeInTheDocument();
    expect(screen.getByText('(1.5 KB)')).toBeInTheDocument();
    expect(screen.getByText('f-2')).toBeInTheDocument();
    expect(container.querySelectorAll('.artifact-card')).toHaveLength(2);

    // Fehlerfreie, leere Zeile ohne Dateien zeigt Leer-Hinweis
    await rerender({
      row: makeRow({ text: '', error: null, files: [] }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(screen.getByText('(Kein Textinhalt in dieser Zeile)')).toBeInTheDocument();
  });

  it('zeigt finish_notice mit und ohne Hinweis', async () => {
    const { container, rerender } = render(JobRowCard, {
      row: makeRow({
        finish: 'MAX_TOKENS',
        finish_notice: {
          warning: 'Abgeschnitten: Limit erreicht.',
          hint: 'Mehr geht im Modus „Hintergrund“.',
        },
      }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    const noticeWithHint = container.querySelector<HTMLElement>('.notice.warn');
    expect(noticeWithHint).not.toBeNull();
    expect(within(noticeWithHint!).getByText('Abgeschnitten: Limit erreicht.')).toBeInTheDocument();
    expect(
      within(noticeWithHint!).getByText('Mehr geht im Modus „Hintergrund“.'),
    ).toBeInTheDocument();

    await rerender({
      row: makeRow({
        finish: 'SAFETY',
        finish_notice: {
          warning: 'Grund „SAFETY“.',
          hint: null,
        },
      }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    const noticeWithoutHint = container.querySelector<HTMLElement>('.notice.warn');
    expect(within(noticeWithoutHint!).getByText('Grund „SAFETY“.')).toBeInTheDocument();
    expect(noticeWithoutHint!.querySelector('p.muted')).toBeNull();
  });

  it('erhält exaktes Whitespace in der Token-, Kosten- und Laufzeitzeile', async () => {
    const { rerender } = render(JobRowCard, {
      row: makeRow({
        usage: { input: 1200, cached: 300, thinking: 50, output: 80, tool: 10 },
        secs: 12,
      }),
      rowUsd: '0.0124',
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    const tokenLine = () => screen.getByText(/^Token: In /).textContent?.replace(/\s+/g, ' ').trim();
    expect(tokenLine()).toBe(
      'Token: In 1.200 · Cache 300 · Denk 50 · Out 80 · Tool 10 · ca. 0,0124 USD · Dauer 12 s',
    );

    await rerender({
      row: makeRow({
        usage: { input: 10, cached: 0, thinking: 0, output: 1, tool: 0 },
        secs: 0,
      }),
      rowUsd: '0.000030',
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(tokenLine()).toBe(
      'Token: In 10 · Cache 0 · Denk 0 · Out 1 · Tool 0 · ca. < 0,0001 USD · Dauer 0 s',
    );

    await rerender({
      row: makeRow({
        usage: { input: 0, cached: 0, thinking: 0, output: 0, tool: 0 },
        secs: null,
      }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(tokenLine()).toBe('Token: In 0 · Cache 0 · Denk 0 · Out 0 · Tool 0');
  });

  it('steuert „Gespräch fortsetzen“ für Demo, actionBusy, Leertext und Klick', async () => {
    const user = userEvent.setup();
    const onContinue = vi.fn();

    const { rerender } = render(JobRowCard, {
      row: makeRow({ key: 'prompt-42', text: 'Antwort' }),
      rowUsd: undefined,
      isDemo: true,
      actionBusy: false,
      onContinue,
    });
    expect(screen.queryByRole('button', { name: 'Gespräch fortsetzen' })).not.toBeInTheDocument();

    await rerender({
      row: makeRow({ key: 'prompt-42', text: '   ' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue,
    });
    expect(screen.getByRole('button', { name: 'Gespräch fortsetzen' })).toBeDisabled();

    await rerender({
      row: makeRow({ key: 'prompt-42', text: 'Antwort' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: true,
      onContinue,
    });
    expect(screen.getByRole('button', { name: 'Gespräch fortsetzen' })).toBeDisabled();

    await rerender({
      row: makeRow({ key: 'prompt-42', text: 'Antwort' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue,
    });
    const btn = screen.getByRole('button', { name: 'Gespräch fortsetzen' });
    expect(btn).toBeEnabled();
    await user.click(btn);
    expect(onContinue).toHaveBeenCalledWith('prompt-42');
  });

  it('kopiert die Antwort über „Als Text kopieren“ als bereinigten Klartext', async () => {
    const user = userEvent.setup();
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: vi.fn().mockResolvedValue(undefined) },
    });

    const { rerender } = render(JobRowCard, {
      row: makeRow({ text: '### Kopf\n\nHallo **Welt**!\n\n- Punkt A\n- Punkt B' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    const copyBtn = screen.getByRole('button', { name: 'Als Text kopieren' });
    await user.click(copyBtn);
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(
      'Kopf\n\nHallo Welt!\n\n• Punkt A\n• Punkt B',
    );
    expect(copyBtn).toHaveTextContent('Kopiert ✓');

    await rerender({
      row: makeRow({ text: '   ' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(screen.queryByRole('button', { name: /Als Text kopieren|Kopiert/ })).not.toBeInTheDocument();
  });
});
