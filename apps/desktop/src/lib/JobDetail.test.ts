import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import type { JobRow } from './api';
import JobDetail from './JobDetail.svelte';
import { makeJobEntry } from '../test/tauriMock';

function baseProps(overrides: Partial<Parameters<typeof JobDetail>[1]> = {}) {
  return {
    job: makeJobEntry(),
    isDemo: false,
    progressStep: undefined,
    pollError: undefined,
    actionBusy: false,
    actionMessage: null,
    geminiKeyConfigured: true,
    onCancel: vi.fn(),
    onDelete: vi.fn(),
    onPollNow: vi.fn(),
    onReuse: vi.fn(),
    onContinue: vi.fn(),
    onUpdateDetails: vi.fn(),
    onGenerateLabel: vi.fn(),
    onExportMarkdown: vi.fn(),
    ...overrides,
  };
}

describe('JobDetail', () => {
  it('blendet Aktionsbuttons im Demo-Modus aus', () => {
    render(JobDetail, baseProps({ isDemo: true }));

    expect(screen.queryByRole('button', { name: 'Abbrechen' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Eingaben übernehmen' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Löschen' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Gespräch fortsetzen' })).not.toBeInTheDocument();
  });

  it('zeigt „Abbrechen“ nur bei laufenden Jobs und ruft onCancel auf', async () => {
    const user = userEvent.setup();
    const onCancel = vi.fn();
    const { rerender } = render(
      JobDetail,
      baseProps({ job: makeJobEntry({ status: 'running', rows: [] }), onCancel }),
    );

    expect(screen.getByText(/automatische Prüfung alle 10 Sekunden/i)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Abbrechen' }));
    expect(onCancel).toHaveBeenCalledWith('batches/test-1');

    for (const status of ['succeeded', 'failed', 'submitting'] as const) {
      await rerender(baseProps({ job: makeJobEntry({ status }), onCancel }));
      expect(screen.queryByRole('button', { name: 'Abbrechen' })).not.toBeInTheDocument();
    }
  });

  it('erfordert eine zweistufige Löschbestätigung und setzt sie beim Jobwechsel zurück', async () => {
    const user = userEvent.setup();
    const onDelete = vi.fn();
    const { rerender } = render(JobDetail, baseProps({ onDelete }));

    await user.click(screen.getByRole('button', { name: 'Löschen' }));
    expect(screen.getByText(/Eintrag samt lokalen Artefakten löschen\?/)).toBeInTheDocument();
    expect(onDelete).not.toHaveBeenCalled();

    // Abbrechen schließt die Bestätigung ohne Löschen
    await user.click(screen.getByRole('button', { name: 'Abbrechen' }));
    expect(screen.queryByText(/Eintrag samt lokalen Artefakten löschen\?/)).not.toBeInTheDocument();
    expect(onDelete).not.toHaveBeenCalled();

    // Wechsel auf anderen Job setzt bestätigenden Zustand zurück
    await user.click(screen.getByRole('button', { name: 'Löschen' }));
    await rerender(baseProps({ job: makeJobEntry({ name: 'batches/test-2' }), onDelete }));
    expect(screen.queryByText(/Eintrag samt lokalen Artefakten löschen\?/)).not.toBeInTheDocument();

    // Endgültig löschen ruft onDelete auf
    await user.click(screen.getByRole('button', { name: 'Löschen' }));
    await user.click(screen.getByRole('button', { name: 'Endgültig löschen' }));
    expect(onDelete).toHaveBeenCalledWith('batches/test-2');

    // Bei submitting ist Löschen ausgeblendet
    await rerender(baseProps({ job: makeJobEntry({ status: 'submitting' }), onDelete }));
    expect(screen.queryByRole('button', { name: 'Löschen' })).not.toBeInTheDocument();
  });

  it('zeigt Poll-Fehler (warn vs err), Progress, Job-Fehler und „Erneut prüfen“', async () => {
    const user = userEvent.setup();
    const onPollNow = vi.fn();
    const { rerender } = render(
      JobDetail,
      baseProps({
        job: makeJobEntry({ status: 'submitting', error: { message: 'Startfehler' } }),
        progressStep: 'Datei wird hochgeladen …',
        actionMessage: { kind: 'ok', text: 'Aktion erfolgreich' },
        pollError: { errors: 1, gave_up: false, message: 'Temporärer Fehler' },
        onPollNow,
      }),
    );

    expect(screen.getByText('Datei wird hochgeladen …')).toBeInTheDocument();
    expect(screen.getByText('Aktion erfolgreich')).toBeInTheDocument();
    expect(screen.getByText('Startfehler')).toBeInTheDocument();
    const warnNotice = screen.getByText(/Abruffehler \(1 in Folge\):/).closest('.notice');
    expect(warnNotice).toHaveClass('warn');

    await user.click(screen.getByRole('button', { name: 'Erneut prüfen' }));
    expect(onPollNow).toHaveBeenCalledWith('batches/test-1');

    await rerender(
      baseProps({
        pollError: { errors: 3, gave_up: true, message: 'HTTP 404' },
        onPollNow,
      }),
    );
    const errNotice = screen
      .getByText(/Automatische Prüfung gestoppt nach 3 Fehlern in Folge:/)
      .closest('.notice');
    expect(errNotice).toHaveClass('err');
  });

  it('steuert „Eingaben übernehmen“ und „Gespräch fortsetzen“ korrekt', async () => {
    const user = userEvent.setup();
    const onReuse = vi.fn();
    const onContinue = vi.fn();
    const job = makeJobEntry({
      rows: [
        {
          key: 'prompt-1',
          prompt: 'Erste Frage',
          text: 'Antwort vorhanden',
          model: 'gemini-4-carbon',
          finish: 'STOP',
          finish_notice: null,
          usage: { input: 10, cached: 0, thinking: 0, output: 5, tool: 0 },
          error: null,
          secs: 2,
          files: [],
        },
        {
          key: 'prompt-2',
          prompt: 'Zweite Frage',
          text: '   ',
          model: 'gemini-4-carbon',
          finish: 'STOP',
          finish_notice: null,
          usage: { input: 10, cached: 0, thinking: 0, output: 0, tool: 0 },
          error: null,
          secs: null,
          files: [],
        },
      ],
    });

    const { rerender } = render(JobDetail, baseProps({ job, onReuse, onContinue }));

    await user.click(screen.getByRole('button', { name: 'Eingaben übernehmen' }));
    expect(onReuse).toHaveBeenCalledWith('batches/test-1');

    const continueButtons = screen.getAllByRole('button', { name: 'Gespräch fortsetzen' });
    expect(continueButtons[0]).toBeEnabled();
    expect(continueButtons[1]).toBeDisabled();

    await user.click(continueButtons[0]);
    expect(onContinue).toHaveBeenCalledWith('batches/test-1', 'prompt-1');

    await rerender(baseProps({ job, actionBusy: true, onReuse, onContinue }));
    expect(screen.getAllByRole('button', { name: 'Gespräch fortsetzen' })[0]).toBeDisabled();
  });
});

describe('JobDetail – Titel- & Beschreibungsbearbeitung', () => {
  it('blendet den Bearbeiten-Button im Demo-Modus aus und sperrt ihn bei submitting', () => {
    const { rerender } = render(JobDetail, baseProps({ isDemo: true }));
    expect(screen.queryByRole('button', { name: 'Name und Beschreibung' })).not.toBeInTheDocument();

    void rerender(baseProps({ job: makeJobEntry({ status: 'submitting' }) }));
    expect(screen.getByRole('button', { name: 'Name und Beschreibung' })).toBeDisabled();
  });

  it('öffnet und schließt den Editor und setzt Felder beim Jobwechsel zurück', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      JobDetail,
      baseProps({
        job: makeJobEntry({
          name: 'batches/edit-1',
          label: 'Erster Titel',
          description: 'Erste Notiz',
        }),
      }),
    );

    await user.click(screen.getByRole('button', { name: 'Name und Beschreibung' }));
    const labelInput = screen.getByLabelText('Name');
    const descriptionInput = screen.getByLabelText('Beschreibung (optional)');
    expect(labelInput).toHaveValue('Erster Titel');
    expect(descriptionInput).toHaveValue('Erste Notiz');

    await user.click(screen.getByRole('button', { name: 'Schließen' }));
    expect(screen.queryByLabelText('Name')).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Name und Beschreibung' }));
    await user.clear(screen.getByLabelText('Name'));
    await user.type(screen.getByLabelText('Name'), 'Verworfener Entwurf');

    await rerender(
      baseProps({
        job: makeJobEntry({
          name: 'batches/edit-2',
          label: 'Zweiter Titel',
          description: null,
        }),
      }),
    );
    expect(screen.queryByLabelText('Name')).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Name und Beschreibung' }));
    expect(screen.getByLabelText('Name')).toHaveValue('Zweiter Titel');
    expect(screen.getByLabelText('Beschreibung (optional)')).toHaveValue('');
  });

  it('speichert Titel/Beschreibung, schützt leere Titel und synchronisiert externe Updates', async () => {
    const user = userEvent.setup();
    const onUpdateDetails = vi.fn();
    const { rerender } = render(
      JobDetail,
      baseProps({
        job: makeJobEntry({
          name: 'batches/edit-1',
          label: 'Alter Titel',
          description: 'Alte Notiz',
        }),
        onUpdateDetails,
      }),
    );

    await user.click(screen.getByRole('button', { name: 'Name und Beschreibung' }));
    const labelInput = screen.getByLabelText('Name');
    const descriptionInput = screen.getByLabelText('Beschreibung (optional)');

    await user.clear(labelInput);
    await user.type(labelInput, 'Neuer Titel');
    await user.clear(descriptionInput);
    await user.type(descriptionInput, 'Neue Notiz');
    await user.click(screen.getByRole('button', { name: 'Speichern' }));
    expect(onUpdateDetails).toHaveBeenLastCalledWith('batches/edit-1', 'Neuer Titel', 'Neue Notiz');

    // Nach persistiertem Update synchronisieren externe Änderungen beide Felder
    await rerender(
      baseProps({
        job: makeJobEntry({
          name: 'batches/edit-1',
          label: 'Neuer Titel',
          description: 'Neue Notiz',
        }),
        onUpdateDetails,
      }),
    );
    await rerender(
      baseProps({
        job: makeJobEntry({
          name: 'batches/edit-1',
          label: 'Extern aktualisiert',
          description: 'Externe Notiz',
        }),
        onUpdateDetails,
      }),
    );
    expect(labelInput).toHaveValue('Extern aktualisiert');
    expect(descriptionInput).toHaveValue('Externe Notiz');

    // Leerer/Whitespace-Titel wird sofort im Eingabefeld auf den bisherigen Wert zurückgesetzt
    await user.clear(labelInput);
    await user.type(labelInput, '   ');
    await user.clear(descriptionInput);
    await user.click(screen.getByRole('button', { name: 'Speichern' }));
    expect(onUpdateDetails).toHaveBeenLastCalledWith('batches/edit-1', '   ', '');
    expect(labelInput).toHaveValue('Extern aktualisiert');
  });

  it('steuert „Name aus dem Prompt erzeugen“ anhand von geminiKeyConfigured und actionBusy', async () => {
    const user = userEvent.setup();
    const onGenerateLabel = vi.fn();
    const { rerender } = render(
      JobDetail,
      baseProps({ geminiKeyConfigured: false, onGenerateLabel }),
    );

    await user.click(screen.getByRole('button', { name: 'Name und Beschreibung' }));
    const generateBtn = screen.getByRole('button', { name: 'Name aus dem Prompt erzeugen' });
    expect(generateBtn).toBeDisabled();
    expect(generateBtn).toHaveAttribute('title', expect.stringMatching(/Gemini API-Key/));
    expect(screen.getByText(/Für das Erzeugen fehlt der Gemini API-Key/)).toBeInTheDocument();

    await rerender(baseProps({ geminiKeyConfigured: true, onGenerateLabel }));
    expect(generateBtn).toBeEnabled();
    expect(screen.queryByText(/Für das Erzeugen fehlt der Gemini API-Key/)).not.toBeInTheDocument();
    await user.click(generateBtn);
    expect(onGenerateLabel).toHaveBeenCalledWith('batches/test-1');

    await rerender(baseProps({ geminiKeyConfigured: true, actionBusy: true, onGenerateLabel }));
    expect(generateBtn).toBeDisabled();
  });
});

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

describe('JobDetail – Zeilenfehler, finish_notice, Kostenvergleich & Metadaten', () => {
  it('zeigt Zeilenfehler als Objekt/String inkl. Teiltext oder Dateien und den Leer-Fall', () => {
    const job = makeJobEntry({
      prompts: {
        'prompt-1': 'Frage 1',
        'prompt-2': 'Frage 2',
        'prompt-3': 'Frage 3',
        'prompt-4': 'Frage 4',
      },
      rows: [
        makeRow({
          key: 'prompt-1',
          prompt: 'Frage 1',
          text: '',
          error: { message: 'Interaktion 404' },
        }),
        makeRow({
          key: 'prompt-2',
          prompt: 'Frage 2',
          text: 'Bereits empfangener Teiltext',
          error: 'Zeitüberschreitung beim Nachladen',
        }),
        makeRow({
          key: 'prompt-3',
          prompt: 'Frage 3',
          text: '',
          error: { code: 500, detail: 'Partial' },
          files: [
            { id: 'f-1', name: 'chart.png', path: null, size: 1536, error: null },
            { id: 'f-2', name: null, path: null, size: null, error: null },
          ],
        }),
        makeRow({
          key: 'prompt-4',
          prompt: 'Frage 4',
          text: '',
          error: null,
          files: [],
        }),
      ],
    });

    const { container } = render(JobDetail, baseProps({ job }));

    const objErr = screen.getByText('Interaktion 404').closest('.notice');
    expect(objErr).toHaveClass('err');
    expect(screen.getByText('Bereits empfangener Teiltext')).toBeInTheDocument();
    const strErr = screen.getByText('Zeitüberschreitung beim Nachladen').closest('.notice');
    expect(strErr).toHaveClass('err');
    const jsonErr = screen.getByText('{"code":500,"detail":"Partial"}').closest('.notice');
    expect(jsonErr).toHaveClass('err');

    // Artefakt-Karten erscheinen auch bei Fehlerzeilen ohne Text (mit und ohne Größe).
    expect(screen.getByText('chart.png')).toBeInTheDocument();
    expect(screen.getByText('(1.5 KB)')).toBeInTheDocument();
    expect(screen.getByText('f-2')).toBeInTheDocument();
    expect(container.querySelectorAll('.artifact-card')).toHaveLength(2);

    // Nur die fehlerfreie, leere Zeile ohne Dateien zeigt den Leer-Hinweis.
    expect(screen.getAllByText('(Kein Textinhalt in dieser Zeile)')).toHaveLength(1);

    const continueButtons = screen.getAllByRole('button', { name: 'Gespräch fortsetzen' });
    expect(continueButtons[0]).toBeDisabled();
    expect(continueButtons[1]).toBeEnabled();
    expect(continueButtons[2]).toBeDisabled();
    expect(continueButtons[3]).toBeDisabled();
  });

  it('zeigt finish_notice für MAX_TOKENS mit Hintergrund-Hinweis sowie SAFETY/FAILED ohne Hinweis', () => {
    const job = makeJobEntry({
      prompts: {
        'prompt-1': 'F1',
        'prompt-2': 'F2',
        'prompt-3': 'F3',
        'prompt-4': 'F4',
      },
      rows: [
        makeRow({
          key: 'prompt-1',
          finish: 'MAX_TOKENS',
          finish_notice: {
            warning: 'Abgeschnitten: Denk- und Ausgabe-Token haben das Limit erreicht.',
            hint: 'Ein Gemini-Batch ist auf 32.768 Ausgabe-Token begrenzt. Mehr geht im Modus „Hintergrund“.',
          },
        }),
        makeRow({
          key: 'prompt-2',
          finish: 'SAFETY',
          finish_notice: {
            warning: 'Die Antwort endete mit dem Grund „SAFETY“ und ist möglicherweise unvollständig.',
            hint: null,
          },
        }),
        makeRow({
          key: 'prompt-3',
          finish: 'FAILED',
          finish_notice: {
            warning: 'Die Antwort endete mit dem Grund „FAILED“ und ist möglicherweise unvollständig.',
            hint: null,
          },
        }),
        makeRow({
          key: 'prompt-4',
          finish: 'STOP',
          finish_notice: null,
        }),
      ],
    });

    const { container } = render(JobDetail, baseProps({ job }));
    const warnNotices = Array.from(container.querySelectorAll<HTMLElement>('.notice.warn'));
    expect(warnNotices).toHaveLength(3);

    expect(
      within(warnNotices[0]).getByText(/Abgeschnitten: Denk- und Ausgabe-Token/),
    ).toBeInTheDocument();
    expect(within(warnNotices[0]).getByText(/32\.768 Ausgabe-Token begrenzt/)).toBeInTheDocument();

    expect(within(warnNotices[1]).getByText(/Grund „SAFETY“/)).toBeInTheDocument();
    expect(warnNotices[1].querySelector('p.muted')).toBeNull();

    expect(within(warnNotices[2]).getByText(/Grund „FAILED“/)).toBeInTheDocument();
    expect(warnNotices[2].querySelector('p.muted')).toBeNull();
  });

  it('zeigt Laufzeit (inkl. 0 s) und Zeilenkosten und lässt beide bei 0 Token / null weg', () => {
    const job = makeJobEntry({
      prompts: {
        'prompt-1': 'F1',
        'prompt-2': 'F2',
        'prompt-3': 'F3',
      },
      rows_usd: {
        'prompt-1': '0.0124',
        'prompt-2': '0.000030',
      },
      rows: [
        makeRow({
          key: 'prompt-1',
          usage: { input: 1200, cached: 300, thinking: 50, output: 80, tool: 10 },
          secs: 12,
        }),
        makeRow({
          key: 'prompt-2',
          usage: { input: 10, cached: 0, thinking: 0, output: 1, tool: 0 },
          secs: 0,
        }),
        makeRow({
          key: 'prompt-3',
          usage: { input: 0, cached: 0, thinking: 0, output: 0, tool: 0 },
          secs: null,
        }),
      ],
    });

    render(JobDetail, baseProps({ job }));

    const tokenLines = screen.getAllByText(/^Token: In /);
    expect(tokenLines[0].textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Token: In 1.200 · Cache 300 · Denk 50 · Out 80 · Tool 10 · ca. 0,0124 USD · Dauer 12 s',
    );
    expect(tokenLines[1].textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Token: In 10 · Cache 0 · Denk 0 · Out 1 · Tool 0 · ca. < 0,0001 USD · Dauer 0 s',
    );
    expect(tokenLines[2].textContent?.replace(/\s+/g, ' ').trim()).toBe(
      'Token: In 0 · Cache 0 · Denk 0 · Out 0 · Tool 0',
    );
    expect(tokenLines[2].textContent).not.toContain('USD');
    expect(tokenLines[2].textContent).not.toContain('Dauer');
  });

  it('rendert Gesamtkosten-Zusammenfassung für Batch, Teilfortschritt/Hintergrund, legacy_sync, fehlenden Preis und leere Zeilen', async () => {
    const batchJob = makeJobEntry({
      provider: 'gemini',
      mode: 'batch',
      status: 'succeeded',
      model: 'gemini-4-carbon',
      prompts: { 'prompt-1': 'F1', 'prompt-2': 'F2' },
      estimated_total_usd: '12',
      rows_usd: { 'prompt-1': '8', 'prompt-2': '4' },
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
    });
    const { container, rerender } = render(JobDetail, baseProps({ job: batchJob }));

    expect(screen.getByText(/Gemini · Batch · gemini-4-carbon · ca\. 12,00 USD/)).toBeInTheDocument();
    const summaryText = () =>
      container.querySelector('.job-summary')?.textContent?.replace(/\s+/g, ' ').trim() ?? '';
    expect(summaryText()).toContain(
      'Geschätzte Kosten: 12,00 USD als Batch. Im Hintergrund-Modus wären es bei gleichen Token 24,0001 USD.',
    );
    expect(summaryText()).toContain(
      'Eingabe-Token gesamt: 1.500, davon aus dem Cache: 500 (33 %), dazu Werkzeug-Eingabe: 250',
    );

    // Teilfortschritt (1 von 3) im Hintergrund-Modus mit Batch-Vergleich ohne Werkzeug-Token
    const partialBgJob = makeJobEntry({
      provider: 'gemini',
      mode: 'background',
      status: 'running',
      model: 'gemini-4-carbon',
      prompts: { 'prompt-1': 'F1', 'prompt-2': 'F2', 'prompt-3': 'F3' },
      estimated_total_usd: '1',
      rows_usd: { 'prompt-1': '1' },
      comparison_label: 'Als Batch',
      comparison_usd: '0.50',
      rows: [
        makeRow({
          key: 'prompt-1',
          usage: { input: 200, cached: 100, thinking: 0, output: 50, tool: 0 },
        }),
      ],
    });
    await rerender(baseProps({ job: partialBgJob }));
    expect(summaryText()).toContain(
      'Geschätzte Kosten der bisher fertigen Prompts (1 von 3): 1,00 USD im Hintergrund-Modus (Standardpreis). Als Batch wären es bei gleichen Token 0,50 USD.',
    );
    expect(summaryText()).not.toContain('Werkzeug-Eingabe');
    expect(container.querySelector('.job-meta')?.textContent?.replace(/\s+/g, ' ')).toContain(
      '(1 von 3 fertig)',
    );

    // legacy_sync ohne Vergleich und mit input === 0
    const legacyJob = makeJobEntry({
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
    });
    await rerender(baseProps({ job: legacyJob }));
    expect(screen.getByText(/Gemini · Alt \(synchron\) · gemini-4-carbon/)).toBeInTheDocument();
    expect(summaryText()).toContain(
      'Geschätzte Kosten: 0,25 USD zum Standardpreis (älterer synchroner Lauf).',
    );
    expect(summaryText()).not.toContain('wären es bei gleichen Token');
    expect(summaryText()).not.toContain('%');

    // Unbekannter Modellpreis (benannt + leerer Modellname als Fallback)
    await rerender(
      baseProps({
        job: makeJobEntry({
          model: 'mein-sondermodell',
          estimated_total_usd: null,
          rows_usd: {},
          comparison_label: null,
          comparison_usd: null,
        }),
      }),
    );
    expect(screen.queryByText(/ca\..*USD/)).not.toBeInTheDocument();
    expect(summaryText()).toContain(
      'Kosten: Für „mein-sondermodell“ ist kein Preis hinterlegt – sie lassen sich nicht schätzen.',
    );

    await rerender(
      baseProps({
        job: makeJobEntry({
          model: '',
          estimated_total_usd: null,
          rows_usd: {},
        }),
      }),
    );
    expect(summaryText()).toContain(
      'Kosten: Für „unbekannt“ ist kein Preis hinterlegt – sie lassen sich nicht schätzen.',
    );

    // Keine Zeilen -> keine Zusammenfassung
    await rerender(baseProps({ job: makeJobEntry({ rows: [] }) }));
    expect(container.querySelector('.job-summary')).toBeNull();
  });

  it('rendert die Metadaten-Leiste mit allen Werten, Singular/Plural, Badges und Fallbacks', async () => {
    const fullJob = makeJobEntry({
      provider: 'claude',
      label: 'Analysebericht',
      created: '2026-12-19T19:30:00',
      prompts: { 'prompt-1': 'Einzige Frage' },
      think: 'high',
      max_out: 32768,
      files: ['bericht.pdf', 'daten.csv'],
      cache: true,
      code: true,
    });
    const { container, rerender } = render(JobDetail, baseProps({ job: fullJob }));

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

    const fallbackJob = makeJobEntry({
      name: 'batches/fallback-id',
      label: '',
      created: '',
      prompts: { 'prompt-1': 'F1', 'prompt-2': 'F2', 'prompt-3': 'F3' },
      think: '   ',
      max_out: 0,
      files: [],
      cache: false,
      code: null,
      rows: [
        makeRow({ key: 'prompt-1' }),
        makeRow({ key: 'prompt-2' }),
        makeRow({ key: 'prompt-3' }),
      ],
    });
    await rerender(baseProps({ job: fallbackJob }));

    expect(screen.getByRole('heading', { name: 'batches/fallback-id' })).toBeInTheDocument();
    expect(metaText()).toContain('Gestartet: unbekannt');
    expect(metaText()).toContain('Prompts: 3 Prompts');
    expect(metaText()).not.toContain('fertig)');
    expect(metaText()).toContain('Denktiefe: unbekannt');
    expect(metaText()).toContain('Max. Ausgabe: unbekannt');
    expect(metaText()).toContain('Dateien: keine');
    expect(screen.queryByText('Prompt-Cache (1 Std.)')).not.toBeInTheDocument();
    expect(screen.queryByText('Code-Ausführung')).not.toBeInTheDocument();
  });

  it('steuert „Als Markdown exportieren“ und reicht job.file_stem weiter', async () => {
    const user = userEvent.setup();
    const onExportMarkdown = vi.fn();
    const job = makeJobEntry({
      name: 'batches/exp-1',
      label: 'Bericht "A/B": Test?',
      file_stem: 'Bericht -A-B- Test',
    });
    const { rerender } = render(JobDetail, baseProps({ job, onExportMarkdown }));

    const exportBtn = screen.getByRole('button', { name: 'Als Markdown exportieren' });
    expect(exportBtn).toBeEnabled();
    await user.click(exportBtn);
    expect(onExportMarkdown).toHaveBeenCalledWith('batches/exp-1', 'Bericht -A-B- Test');

    await rerender(baseProps({ job: makeJobEntry({ rows: [] }), onExportMarkdown }));
    expect(exportBtn).toBeDisabled();

    await rerender(baseProps({ job: makeJobEntry({ status: 'submitting' }), onExportMarkdown }));
    expect(exportBtn).toBeDisabled();

    await rerender(baseProps({ isDemo: true, onExportMarkdown }));
    expect(screen.queryByRole('button', { name: 'Als Markdown exportieren' })).not.toBeInTheDocument();
  });

  it('zeigt „Gesendete Anfrage im Detail“ auch ohne Ergebniszeilen und im Demo-Modus', async () => {
    const user = userEvent.setup();
    const runningJob = makeJobEntry({
      name: 'batches/running-detail',
      status: 'running',
      files: ['eins.pdf', 'zwei.csv'],
      system: 'Strikte Systemregel.',
      prompts: { 'prompt-2': 'Zweite Frage', 'prompt-1': 'Erste Frage' },
      rows: [],
    });

    const { container, rerender } = render(JobDetail, baseProps({ job: runningJob }));
    const details = container.querySelector<HTMLDetailsElement>('.request-details')!;
    expect(details).not.toBeNull();
    expect(details.open).toBe(false);

    await user.click(details.querySelector('summary')!);
    expect(container.textContent?.replace(/\s+/g, ' ')).toContain(
      'Dateien (Reihenfolge in jeder Anfrage): 1. eins.pdf, 2. zwei.csv',
    );
    expect(screen.getByText('Strikte Systemregel.')).toBeInTheDocument();

    await rerender(baseProps({ job: runningJob, isDemo: true }));
    expect(container.querySelector('.request-details')).not.toBeNull();
  });

  it('setzt geöffnete Zeilen-Details beim Jobwechsel mit gleichem row.key zurück', async () => {
    const user = userEvent.setup();
    const rawUsage = { cache_creation: { ephemeral_1h_input_tokens: 42 } };
    const jobA = makeJobEntry({
      name: 'batches/switch-a',
      rows: [
        makeRow({
          key: 'prompt-1',
          prompt: 'Prompt A',
          text: 'Antwort A',
          usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0, raw: rawUsage },
        }),
      ],
    });
    const jobB = makeJobEntry({
      name: 'batches/switch-b',
      rows: [
        makeRow({
          key: 'prompt-1',
          prompt: 'Prompt B',
          text: 'Antwort B',
          usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0, raw: rawUsage },
        }),
      ],
    });

    const { container, rerender } = render(JobDetail, baseProps({ job: jobA }));
    await user.click(screen.getByRole('button', { name: 'Prompt im Wortlaut' }));
    await user.click(screen.getByRole('button', { name: 'Verlaufstext zeigen' }));
    const rawDetailsA = container.querySelector<HTMLDetailsElement>('.row-raw-usage')!;
    await user.click(rawDetailsA.querySelector('summary')!);
    expect(rawDetailsA.open).toBe(true);

    await rerender(baseProps({ job: jobB }));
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
});

describe('JobDetail – Laufstatus', () => {
  const runningJob = () =>
    makeJobEntry({
      status: 'running',
      provider_state: 'JOB_STATE_RUNNING',
      created: '2026-12-28T20:00:00',
      rows: [],
    });

  it('zeigt Anbieter-Status, Laufzeit, letzte Prüfung und Hinweis zur Dauer', () => {
    vi.useFakeTimers();
    try {
      const now = Date.parse('2026-12-28T21:05:00');
      vi.setSystemTime(now);
      render(JobDetail, baseProps({ job: runningJob(), lastCheckedAt: now - 4000 }));

      const box = screen.getByRole('status');
      expect(within(box).getByText('Wird beim Anbieter verarbeitet')).toBeInTheDocument();
      expect(within(box).getByText('JOB_STATE_RUNNING')).toBeInTheDocument();
      expect(box).toHaveTextContent('Läuft seit 1 Std. 5 Min.');
      expect(box).toHaveTextContent('vor 4 s');
      expect(box).toHaveTextContent('alle 10 Sekunden');
      expect(box).toHaveTextContent('bis zu 24 Stunden');
      expect(box).not.toHaveTextContent('keine erfolgreiche Statusabfrage');
    } finally {
      vi.useRealTimers();
    }
  });

  it('warnt, wenn die letzte erfolgreiche Prüfung über eine Minute zurückliegt', () => {
    vi.useFakeTimers();
    try {
      const now = Date.parse('2026-12-28T21:05:00');
      vi.setSystemTime(now);
      render(JobDetail, baseProps({ job: runningJob(), lastCheckedAt: now - 61_000 }));
      expect(screen.getByText(/Seit über einer Minute keine erfolgreiche Statusabfrage/)).toBeInTheDocument();
    } finally {
      vi.useRealTimers();
    }
  });

  it('erklärt, dass noch keine Prüfung erfolgt ist, und „Jetzt prüfen“ ruft onPollNow auf', async () => {
    const user = userEvent.setup();
    const onPollNow = vi.fn();
    render(JobDetail, baseProps({ job: runningJob(), onPollNow }));
    expect(screen.getByText(/Noch keine erfolgreiche Prüfung/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Jetzt prüfen' }));
    expect(onPollNow).toHaveBeenCalledWith('batches/test-1');
  });

  it('blendet „Jetzt prüfen“ im Demo-Modus sowie die Box bei Fertig und Live-Chat aus', () => {
    const { unmount } = render(JobDetail, baseProps({ job: runningJob(), isDemo: true }));
    expect(screen.getByRole('status')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Jetzt prüfen' })).toBeNull();
    unmount();

    const done = render(JobDetail, baseProps({ job: makeJobEntry({ status: 'succeeded' }) }));
    expect(screen.queryByRole('status')).toBeNull();
    done.unmount();

    render(JobDetail, baseProps({ job: { ...runningJob(), mode: 'live_chat' } }));
    expect(screen.queryByRole('status')).toBeNull();
  });
});
