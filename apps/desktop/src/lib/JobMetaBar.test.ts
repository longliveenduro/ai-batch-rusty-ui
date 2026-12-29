import { render, screen } from '@testing-library/svelte';
import { describe, expect, it } from 'vitest';
import JobMetaBar from './JobMetaBar.svelte';
import { makeJobEntry } from '../test/tauriMock';

describe('JobMetaBar', () => {
  it('rendert Kopfzeile, Beschreibung, Preis-Whitespace und Status-Badge', () => {
    const { rerender } = render(JobMetaBar, {
      job: makeJobEntry({
        provider: 'gemini',
        mode: 'batch',
        status: 'succeeded',
        model: 'gemini-4-carbon',
        label: 'Analysebericht',
        description: 'Kurznotiz zum Lauf',
        estimated_total_usd: '12',
      }),
    });

    expect(screen.getByRole('heading', { name: 'Analysebericht' })).toBeInTheDocument();
    expect(screen.getByText('Kurznotiz zum Lauf')).toBeInTheDocument();
    expect(
      screen.getByText('Gemini · Batch · gemini-4-carbon · ca. 12,00 USD'),
    ).toBeInTheDocument();
    expect(screen.getByText('Fertig')).toHaveClass('badge', 'ok');

    void rerender({
      job: makeJobEntry({
        name: 'batches/fallback-id',
        label: '',
        description: '   ',
        status: 'failed',
        estimated_total_usd: null,
      }),
    });

    expect(screen.getByRole('heading', { name: 'batches/fallback-id' })).toBeInTheDocument();
    expect(document.querySelector('.job-description')).toBeNull();
    expect(screen.getByText('Gemini · Batch · gemini-4-carbon')).toBeInTheDocument();
    expect(screen.queryByText(/USD/)).not.toBeInTheDocument();
    expect(screen.getByText('Fehlgeschlagen')).toHaveClass('badge', 'err');
  });

  it('rendert Metadaten-Leiste mit Singular, Plural, Teilfortschritt, Fallbacks und Badges', async () => {
    const { container, rerender } = render(JobMetaBar, {
      job: makeJobEntry({
        provider: 'claude',
        created: '2026-12-19T19:30:00',
        prompts: { 'prompt-1': 'Einzige Frage' },
        think: 'high',
        max_out: 32768,
        files: ['bericht.pdf', 'daten.csv'],
        cache: true,
        code: true,
        rows: [],
      }),
    });

    const metaText = () =>
      container.querySelector('.job-meta')?.textContent?.replace(/\s+/g, ' ').trim() ?? '';

    expect(metaText()).toContain('Gestartet: 19.12.2026, 19:30');
    expect(metaText()).toContain('Prompts: 1 Prompt');
    expect(metaText()).not.toContain('1 Prompts');
    expect(metaText()).toContain('Denktiefe: high');
    expect(metaText()).toContain('Max. Ausgabe: 32.768 Token');
    expect(metaText()).toContain('Dateien: bericht.pdf, daten.csv');
    expect(screen.getByText('Prompt-Cache (1 Std.)')).toBeInTheDocument();
    expect(screen.getByText('Code-Ausführung')).toBeInTheDocument();

    await rerender({
      job: makeJobEntry({
        created: '',
        prompts: { 'prompt-1': 'F1', 'prompt-2': 'F2', 'prompt-3': 'F3' },
        think: '   ',
        max_out: 0,
        files: [],
        cache: false,
        code: null,
        rows: [
          {
            key: 'prompt-1',
            prompt: 'F1',
            text: 'Antwort',
            model: 'gemini-4-carbon',
            finish: 'STOP',
            finish_notice: null,
            usage: { input: 10, cached: 0, thinking: 0, output: 5, tool: 0 },
            error: null,
            secs: null,
            files: [],
          },
        ],
      }),
    });

    expect(metaText()).toContain('Gestartet: unbekannt');
    expect(metaText()).toContain('Prompts: 3 Prompts (1 von 3 fertig)');
    expect(metaText()).toContain('Denktiefe: unbekannt');
    expect(metaText()).toContain('Max. Ausgabe: unbekannt');
    expect(metaText()).toContain('Dateien: keine');
    expect(screen.queryByText('Prompt-Cache (1 Std.)')).not.toBeInTheDocument();
    expect(screen.queryByText('Code-Ausführung')).not.toBeInTheDocument();

    await rerender({
      job: makeJobEntry({
        provider: 'gemini',
        cache: true,
        code: false,
      }),
    });
    expect(screen.getByText('Prompt-Cache (5 Min.)')).toBeInTheDocument();
  });
});
