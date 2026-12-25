import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { JobRow } from './api';
import JobRowCard from './JobRowCard.svelte';
import { conversationText } from './talk';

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

  it('zeigt gekürzte Prompt-Vorschau, „Prompt im Wortlaut“ inkl. Fortsetzungs-Hinweis und Kopierbutton', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const continuedPrompt = conversationText([['Frage 1', 'Antwort 1']], 'Folgefrage '.repeat(12));
    render(JobRowCard, {
      jobName: 'batches/p-1',
      row: makeRow({ prompt: continuedPrompt }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    expect(screen.getByText(/↪ Folgefrage/)).toBeInTheDocument();
    expect(screen.getByText(/…/)).toBeInTheDocument();

    const toggle = screen.getByRole('button', { name: 'Prompt im Wortlaut' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');

    expect(
      screen.getByText(
        /Setzt ein früheres Gespräch fort: Der Prompt enthält den Verlauf von 1 Runde\(n\) vor dem neuen Prompt\./,
      ),
    ).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Prompt prompt-1 kopieren' }));
    expect(writeText).toHaveBeenCalledWith(continuedPrompt);
  });

  it('zeigt „Verlaufstext zeigen“ inkl. mehrstufigem Verlauf auch im Demo-Modus und blendet es bei leerer Antwort aus', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const round2Prompt = conversationText([['Frage 1', 'Antwort 1']], 'Frage 2');
    const { rerender } = render(JobRowCard, {
      jobName: 'demo/preview',
      row: makeRow({ prompt: round2Prompt, text: 'Antwort 2' }),
      rowUsd: undefined,
      isDemo: true,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    const historyBtn = screen.getByRole('button', { name: 'Verlaufstext zeigen' });
    expect(historyBtn).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('button', { name: 'Gespräch fortsetzen' })).not.toBeInTheDocument();

    await user.click(historyBtn);
    expect(historyBtn).toHaveAttribute('aria-expanded', 'true');
    const expectedHistory = conversationText([
      ['Frage 1', 'Antwort 1'],
      ['Frage 2', 'Antwort 2'],
    ]);
    expect(screen.getByText(/Verlauf aus 2 Runde\(n\),/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Verlaufstext kopieren' }));
    expect(writeText).toHaveBeenCalledWith(expectedHistory);

    await rerender({
      jobName: 'demo/preview',
      row: makeRow({ prompt: '', text: '   ' }),
      fallbackPrompt: 'Fallback-Frage',
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(screen.queryByRole('button', { name: 'Verlaufstext zeigen' })).not.toBeInTheDocument();
    expect(screen.getByText(/Fallback-Frage/)).toBeInTheDocument();
  });

  it('steuert „Roh-Usage (JSON)“ und setzt offene Detail-Ansichten bei Identitätswechsel zurück', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    const claudeRaw = {
      cache_creation: {
        ephemeral_5m_input_tokens: 15,
        ephemeral_1h_input_tokens: 45,
      },
    };
    const { container, rerender } = render(JobRowCard, {
      jobName: 'batches/j1',
      row: makeRow({ usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0 } }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(container.querySelector('.row-raw-usage')).toBeNull();

    for (const emptyRaw of [null, {}]) {
      await rerender({
        jobName: 'batches/j1',
        row: makeRow({
          usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0, raw: emptyRaw },
        }),
        rowUsd: undefined,
        isDemo: false,
        actionBusy: false,
        onContinue: vi.fn(),
      });
      expect(container.querySelector('.row-raw-usage')).toBeNull();
    }

    await rerender({
      jobName: 'batches/j1',
      row: makeRow({
        usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0, raw: claudeRaw },
      }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });

    const rawDetails = container.querySelector<HTMLDetailsElement>('.row-raw-usage')!;
    expect(rawDetails.open).toBe(false);
    await user.click(screen.getByRole('button', { name: 'Prompt im Wortlaut' }));
    await user.click(screen.getByRole('button', { name: 'Verlaufstext zeigen' }));
    await user.click(rawDetails.querySelector('summary')!);
    expect(rawDetails.open).toBe(true);
    expect(screen.getByText(/ephemeral_1h_input_tokens/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Roh-Usage von prompt-1 kopieren' }));
    expect(writeText).toHaveBeenCalledWith(JSON.stringify(claudeRaw, null, 2));

    // Jobwechsel mit identischem row.key schließt alle drei Bereiche
    await rerender({
      jobName: 'batches/j2',
      row: makeRow({
        usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0, raw: claudeRaw },
      }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
    });
    expect(screen.getByRole('button', { name: 'Prompt im Wortlaut' })).toHaveAttribute(
      'aria-expanded',
      'false',
    );
    expect(screen.getByRole('button', { name: 'Verlaufstext zeigen' })).toHaveAttribute(
      'aria-expanded',
      'false',
    );
    expect(container.querySelector<HTMLDetailsElement>('.row-raw-usage')!.open).toBe(false);
  });

  it('zeigt Denkprozess für Zeilen mit thinking und ruft onStartLiveChat auf', async () => {
    const user = userEvent.setup();
    const onStartLiveChat = vi.fn();
    render(JobRowCard, {
      jobName: 'batches/think-1',
      row: makeRow({ key: 'prompt-7', thinking: 'Interne Skizze', text: 'Ergebnis' }),
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
      onStartLiveChat,
    });

    expect(screen.getByText('Denkprozess')).toBeInTheDocument();
    expect(screen.getByText('Interne Skizze')).toBeInTheDocument();

    const liveChatBtn = screen.getByRole('button', { name: 'Live-Chat starten' });
    await user.click(liveChatBtn);
    expect(onStartLiveChat).toHaveBeenCalledWith('prompt-7');
  });

  it('steuert „Erneut herunterladen“ nur für Claude außerhalb von Demo/Busy und leitet Updates weiter', async () => {
    const user = userEvent.setup();
    const onArtifactUpdated = vi.fn();
    const healed = {
      id: 'cl-err-1',
      name: 'bericht.pdf',
      path: 'artifacts/live/cl/prompt-1/cl-err-1/bericht.pdf',
      size: 512,
      error: null,
    };
    const { setupTauriMocks } = await import('../test/tauriMock');
    setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'retry_artifact_download') return healed;
        return undefined;
      },
    });
    const failedRow = makeRow({
      files: [
        {
          id: 'cl-err-1',
          name: 'bericht.pdf',
          path: null,
          size: null,
          error: 'HTTP 500',
        },
      ],
    });

    const { rerender } = render(JobRowCard, {
      jobName: 'live/gem',
      provider: 'gemini',
      row: failedRow,
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
      onArtifactUpdated,
    });
    expect(screen.queryByRole('button', { name: 'Erneut herunterladen' })).not.toBeInTheDocument();

    await rerender({
      jobName: 'live/cl',
      provider: 'claude',
      row: failedRow,
      rowUsd: undefined,
      isDemo: true,
      actionBusy: false,
      onContinue: vi.fn(),
      onArtifactUpdated,
    });
    expect(screen.queryByRole('button', { name: 'Erneut herunterladen' })).not.toBeInTheDocument();

    await rerender({
      jobName: 'live/cl',
      provider: 'claude',
      row: failedRow,
      rowUsd: undefined,
      isDemo: false,
      actionBusy: false,
      onContinue: vi.fn(),
      onArtifactUpdated,
    });
    await user.click(screen.getByRole('button', { name: 'Erneut herunterladen' }));
    expect(onArtifactUpdated).toHaveBeenCalledWith(healed);
  });
});
