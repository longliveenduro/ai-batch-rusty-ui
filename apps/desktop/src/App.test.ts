import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import App from './App.svelte';
import {
  defaultKeyStatuses,
  makeJobEntry,
  makeReusedInputs,
  setupTauriMocks,
} from './test/tauriMock';

describe('App – Start-Validierung & Start-Fluss', () => {
  it('sperrt den Start-Button für unfertige Anbieter (#4/#5) und fehlenden Key', async () => {
    const user = userEvent.setup();
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: false }),
      onInvoke(cmd, args) {
        if (cmd === 'validate_files') {
          const filenames = (args?.filenames as string[]) ?? [];
          return filenames.includes('bad.zip') ? ['„bad.zip“: Dateityp nicht unterstützt.'] : [];
        }
        return undefined;
      },
    });
    render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    await waitFor(() => {
      expect(screen.getByText(/Für Gemini ist kein API-Key hinterlegt\./)).toBeInTheDocument();
    });
    expect(screen.getByText('GEMINI_API_KEY')).toBeInTheDocument();
    expect(startBtn).toBeDisabled();

    // OpenAI: !batch_ready mit Hinweis auf #4
    await user.click(screen.getByRole('button', { name: 'OpenAI' }));
    expect(await screen.findByText(/Issue #4/)).toBeInTheDocument();
    expect(startBtn).toBeDisabled();

    // Claude: !batch_ready mit Hinweis auf #5
    await user.click(screen.getByRole('button', { name: 'Claude' }));
    expect(await screen.findByText(/Issue #5/)).toBeInTheDocument();
    expect(startBtn).toBeDisabled();
    expect(tauri.calls.length).toBeGreaterThan(0);
  });

  it('sperrt den Start-Button bei Dateiproblemen und bei 0 Prompts', async () => {
    const user = userEvent.setup();
    setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true }),
      dialogResult: ['/tmp/bad.zip'],
      onInvoke(cmd, args) {
        if (cmd === 'validate_files') {
          const filenames = (args?.filenames as string[]) ?? [];
          return filenames.includes('bad.zip') ? ['„bad.zip“: Dateityp nicht unterstützt.'] : [];
        }
        return undefined;
      },
    });
    render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    await waitFor(() => expect(startBtn).toBeEnabled());

    // Dateiproblem sperrt Start
    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(await screen.findByText('„bad.zip“: Dateityp nicht unterstützt.')).toBeInTheDocument();
    expect(startBtn).toBeDisabled();

    // Datei entfernen -> wieder frei
    await user.click(screen.getByRole('button', { name: 'Alle entfernen' }));
    await waitFor(() => expect(startBtn).toBeEnabled());

    // 0 Prompts (nur Trenner) -> gesperrt
    const promptsInput = screen.getByLabelText(/Prompts/i);
    await user.clear(promptsInput);
    await user.type(promptsInput, '   \n---\n   ');
    expect(startBtn).toBeDisabled();
  });

  it('startet einen Job erfolgreich und zeigt Fehler bei abgelehntem start_job', async () => {
    const user = userEvent.setup();
    let failStart = false;
    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'start_job') {
          if (failStart) throw new Error('Start abgelehnt');
          return 'lokal/placeholder-1';
        }
        return undefined;
      },
    });
    render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    await waitFor(() => expect(startBtn).toBeEnabled());

    const labelInput = screen.getByLabelText('Name (optional)');
    await user.type(labelInput, 'Mein Lauf');
    await user.click(startBtn);

    expect(
      await screen.findByText(/Job gestartet\. Der Status wird alle 10 Sekunden/),
    ).toBeInTheDocument();
    expect(labelInput).toHaveValue('');
    const startCall = tauri.calls.find((c) => c.cmd === 'start_job');
    expect(startCall?.args?.request).toMatchObject({
      provider: 'gemini',
      mode: 'batch',
      label: 'Mein Lauf',
      auto_name: true,
    });

    failStart = true;
    await user.click(startBtn);
    expect(await screen.findByText(/Start abgelehnt/)).toBeInTheDocument();
  });
});

describe('App – Live-Updates via job-event unabhängig vom Tab', () => {
  it('verarbeitet progress, updated (inkl. previous_name), poll_error und removed', async () => {
    const user = userEvent.setup();
    const placeholderJob = makeJobEntry({
      name: 'lokal/p1',
      label: 'Platzhalter-Job',
      status: 'submitting',
      rows: [],
    });
    const runningJob = makeJobEntry({
      name: 'batches/r1',
      label: 'Laufender Job',
      status: 'running',
      rows: [],
    });
    let failPollNow = true;

    const tauri = setupTauriMocks({
      jobs: [placeholderJob],
      onInvoke(cmd) {
        if (cmd === 'start_job') return 'lokal/p1';
        if (cmd === 'poll_job_now') {
          if (failPollNow) throw new Error('Poll fehlgeschlagen');
          return null;
        }
        return undefined;
      },
    });
    render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    await waitFor(() => expect(startBtn).toBeEnabled());
    await user.click(startBtn);
    await waitFor(() => expect(tauri.listenerCount('job-event')).toBe(1));

    // progress auf Tab „Neue Anfrage“
    tauri.emitJobEvent({ kind: 'progress', name: 'lokal/p1', step: 'Upload 1/1' });
    expect(await screen.findByText('Upload 1/1')).toBeInTheDocument();

    // updated mit previous_name während noch „Neue Anfrage“ aktiv ist
    tauri.setJobs([runningJob]);
    tauri.emitJobEvent({
      kind: 'updated',
      name: 'batches/r1',
      previous_name: 'lokal/p1',
      status: 'running',
    });
    await waitFor(() => {
      expect(screen.queryByText('Upload 1/1')).not.toBeInTheDocument();
    });

    // poll_error während noch Tab „Neue Anfrage“ aktiv ist
    tauri.emitJobEvent({
      kind: 'poll_error',
      name: 'batches/r1',
      errors: 3,
      gave_up: true,
      message: 'HTTP 404 Not Found',
    });

    // Wechsel zu „Jobs & Ergebnisse“: batches/r1 muss selektiert sein & Poll-Fehler sichtbar
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    expect(await screen.findByRole('heading', { name: 'Laufender Job' })).toBeInTheDocument();
    expect(screen.getByText(/HTTP 404 Not Found/)).toBeInTheDocument();

    // Fehlerpfad bei „Erneut prüfen“
    await user.click(screen.getByRole('button', { name: 'Erneut prüfen' }));
    expect(await screen.findByText(/Poll fehlgeschlagen/)).toBeInTheDocument();

    // Positivpfad bei „Erneut prüfen“
    failPollNow = false;
    await user.click(screen.getByRole('button', { name: 'Erneut prüfen' }));
    await waitFor(() => {
      expect(screen.queryByText(/HTTP 404 Not Found/)).not.toBeInTheDocument();
    });
    expect(tauri.calls).toContainEqual({ cmd: 'poll_job_now', args: { name: 'batches/r1' } });

    // removed räumt Eintrag ab
    tauri.setJobs([]);
    tauri.emitJobEvent({ kind: 'removed', name: 'batches/r1' });
    await waitFor(() => {
      expect(screen.queryByRole('heading', { name: 'Laufender Job' })).not.toBeInTheDocument();
    });
  });
});

describe('App – Verlaufsaktionen & Eingabenübernahme', () => {
  it('unterstützt Abbrechen und zweistufiges Löschen', async () => {
    const user = userEvent.setup();
    const job = makeJobEntry({ name: 'batches/live-1', label: 'Live-Job', status: 'running', rows: [] });
    const tauri = setupTauriMocks({
      jobs: [job],
      onInvoke(cmd) {
        if (cmd === 'cancel_job') return null;
        if (cmd === 'delete_job') {
          tauri.setJobs([]);
          return true;
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Abbrechen' }));
    expect(
      await screen.findByText(/Abbruch angefordert\. Der Status wird aktualisiert\./),
    ).toBeInTheDocument();
    expect(tauri.calls).toContainEqual({ cmd: 'cancel_job', args: { name: 'batches/live-1' } });

    await user.click(screen.getByRole('button', { name: 'Löschen' }));
    await user.click(screen.getByRole('button', { name: 'Endgültig löschen' }));
    await waitFor(() => {
      expect(tauri.calls).toContainEqual({ cmd: 'delete_job', args: { name: 'batches/live-1' } });
    });
  });

  it('befüllt das Formular nach Eingaben übernehmen inkl. eigenem Modell und eigener Denktiefe', async () => {
    const user = userEvent.setup();
    const job = makeJobEntry({ name: 'batches/done-1', label: 'Fertiger Lauf' });
    const reused = makeReusedInputs({
      provider: 'gemini',
      mode: 'background',
      model: 'gemini-custom-99',
      think: 'ultra',
      system: 'Benutzerdefinierte Systemregel',
      prompts_text: 'Weiterführender Prompt',
      max_out: 65536,
      code: true,
      file_paths: ['/tmp/spec.pdf'],
      note: 'Eingaben wurden übernommen (1 Datei fehlt).',
    });
    setupTauriMocks({
      jobs: [job],
      onInvoke(cmd) {
        if (cmd === 'reuse_job_inputs') return reused;
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Eingaben übernehmen' }));

    expect(
      await screen.findByText('Eingaben wurden übernommen (1 Datei fehlt).'),
    ).toBeInTheDocument();
    const modelSelect = screen.getByLabelText('Modell') as HTMLSelectElement;
    expect(modelSelect.value).toBe('gemini-custom-99');
    expect(within(modelSelect).getByText('gemini-custom-99 (eigen)')).toBeInTheDocument();

    const effortSelect = screen.getByLabelText(/^Denktiefe \(Stand/i) as HTMLSelectElement;
    expect(effortSelect.value).toBe('ultra');
    expect(within(effortSelect).getByRole('option', { name: 'ultra' })).toBeInTheDocument();

    expect(screen.getByLabelText('Systemanweisung')).toHaveValue('Benutzerdefinierte Systemregel');
    expect(screen.getByLabelText(/Prompts/i)).toHaveValue('Weiterführender Prompt');
    expect(screen.getByLabelText(/Max\. Ausgabe-Token/i)).toHaveValue(65536);
    expect(screen.getByText('spec.pdf')).toBeInTheDocument();
  });

  it('befüllt das Formular nach Gespräch fortsetzen und zeigt Fehler ohne Tabwechsel', async () => {
    const user = userEvent.setup();
    const job = makeJobEntry({ name: 'batches/talk-1', label: 'Gespräch' });
    let failContinue = true;
    const tauri = setupTauriMocks({
      jobs: [job],
      onInvoke(cmd) {
        if (cmd === 'continue_job_conversation') {
          if (failContinue) throw new Error('Kein Antworttext');
          return makeReusedInputs({
            model: 'gemini-custom-talk',
            think: 'extra',
            prompts_text: '[Gesprächsverlauf]\n...\n[Neue Nachfrage]\n',
            note: 'Verlauf übernommen.',
          });
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Gespräch fortsetzen' }));
    expect(await screen.findByText(/Kein Antworttext/)).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Gespräch' })).toBeInTheDocument();

    failContinue = false;
    await user.click(screen.getByRole('button', { name: 'Gespräch fortsetzen' }));
    expect(await screen.findByText('Verlauf übernommen.')).toBeInTheDocument();
    expect(screen.getByLabelText('Modell')).toHaveValue('gemini-custom-talk');
    expect(screen.getByLabelText(/^Denktiefe \(Stand/i)).toHaveValue('extra');
    expect(tauri.calls).toContainEqual({
      cmd: 'continue_job_conversation',
      args: { name: 'batches/talk-1', rowKey: 'prompt-1' },
    });
  });
});
