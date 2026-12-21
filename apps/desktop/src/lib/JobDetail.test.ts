import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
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

    expect(screen.getByText(/Status wird alle 10 Sekunden/i)).toBeInTheDocument();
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
