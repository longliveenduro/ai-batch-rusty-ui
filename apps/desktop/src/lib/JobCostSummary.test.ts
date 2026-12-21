import { render } from '@testing-library/svelte';
import { describe, expect, it } from 'vitest';
import type { JobRow } from './api';
import JobCostSummary from './JobCostSummary.svelte';
import { makeJobEntry } from '../test/tauriMock';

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

describe('JobCostSummary', () => {
  it('rendert nichts bei leeren Ergebniszeilen', () => {
    const { container } = render(JobCostSummary, {
      job: makeJobEntry({ rows: [] }),
    });

    expect(container.querySelector('.job-summary')).toBeNull();
  });

  it('rendert Batch-Kosten, Vergleich und exaktes Token-Whitespace', () => {
    const { container } = render(JobCostSummary, {
      job: makeJobEntry({
        provider: 'gemini',
        mode: 'batch',
        status: 'succeeded',
        prompts: { 'prompt-1': 'F1', 'prompt-2': 'F2' },
        estimated_total_usd: '12',
        comparison_label: 'Im Hintergrund-Modus',
        comparison_usd: '24.00006',
        rows: [
          makeRow({
            key: 'prompt-1',
            usage: { input: 1000, cached: 500, thinking: 0, output: 100, tool: 250 },
          }),
          makeRow({
            key: 'prompt-2',
            usage: { input: 500, cached: 0, thinking: 0, output: 50, tool: 0 },
          }),
        ],
      }),
    });

    const rawText = container.querySelector('.job-summary')?.textContent ?? '';
    const normalized = rawText.replace(/\s+/g, ' ').trim();

    expect(normalized).toContain(
      'Geschätzte Kosten: 12,00 USD als Batch. Im Hintergrund-Modus wären es bei gleichen Token 24,0001 USD.',
    );
    expect(normalized).toContain(
      'Eingabe-Token gesamt: 1.500, davon aus dem Cache: 500 (33 %), dazu Werkzeug-Eingabe: 250',
    );
    // Exaktes Whitespace-Verhalten vor Klammer und ohne Lücke vor dem Komma
    expect(rawText.replace(/\s+/g, ' ')).toContain('500 (33 %), dazu Werkzeug-Eingabe: 250');
  });

  it('rendert Teilfortschritt, legacy_sync ohne Cache-Prozent und unbekannten Modellpreis', async () => {
    const { container, rerender } = render(JobCostSummary, {
      job: makeJobEntry({
        mode: 'background',
        status: 'running',
        prompts: { 'prompt-1': 'F1', 'prompt-2': 'F2', 'prompt-3': 'F3' },
        estimated_total_usd: '1',
        comparison_label: 'Als Batch',
        comparison_usd: '0.50',
        rows: [
          makeRow({
            key: 'prompt-1',
            usage: { input: 200, cached: 100, thinking: 0, output: 50, tool: 0 },
          }),
        ],
      }),
    });

    const summaryText = () =>
      container.querySelector('.job-summary')?.textContent?.replace(/\s+/g, ' ').trim() ?? '';

    expect(summaryText()).toContain(
      'Geschätzte Kosten der bisher fertigen Prompts (1 von 3): 1,00 USD im Hintergrund-Modus (Standardpreis). Als Batch wären es bei gleichen Token 0,50 USD.',
    );
    expect(summaryText()).not.toContain('Werkzeug-Eingabe');

    await rerender({
      job: makeJobEntry({
        mode: 'batch',
        status: 'legacy_sync',
        estimated_total_usd: '0.25',
        comparison_label: null,
        comparison_usd: null,
        rows: [
          makeRow({
            key: 'prompt-1',
            usage: { input: 0, cached: 0, thinking: 0, output: 10, tool: 0 },
          }),
        ],
      }),
    });

    expect(summaryText()).toContain(
      'Geschätzte Kosten: 0,25 USD zum Standardpreis (älterer synchroner Lauf).',
    );
    expect(summaryText()).not.toContain('wären es bei gleichen Token');
    expect(summaryText()).not.toContain('%');

    await rerender({
      job: makeJobEntry({
        model: 'mein-sondermodell',
        estimated_total_usd: null,
        comparison_label: null,
        comparison_usd: null,
      }),
    });
    expect(summaryText()).toContain(
      'Kosten: Für „mein-sondermodell“ ist kein Preis hinterlegt – sie lassen sich nicht schätzen.',
    );

    await rerender({
      job: makeJobEntry({
        model: '',
        estimated_total_usd: null,
      }),
    });
    expect(summaryText()).toContain(
      'Kosten: Für „unbekannt“ ist kein Preis hinterlegt – sie lassen sich nicht schätzen.',
    );
  });
});
