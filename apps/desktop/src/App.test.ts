import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import App from './App.svelte';
import { APP_VERSION, type JobEntry } from './lib/api';
import {
  defaultAppInfo,
  defaultKeyStatuses,
  makeJobEntry,
  makeReusedInputs,
  saveDialogMock,
  setupTauriMocks,
} from './test/tauriMock';

function matchesSearch(job: JobEntry, query: string): boolean {
  const trimmed = query.trim();
  if (!trimmed) return true;
  const haystack = [
    job.label,
    job.name,
    job.model,
    job.description ?? '',
    ...job.files,
    ...Object.values(job.prompts),
  ]
    .join('\n')
    .toLowerCase();
  return trimmed.split(/\s+/).every((word) => haystack.includes(word.toLowerCase()));
}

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
    await waitFor(() => {
      expect(screen.getByLabelText('Name (optional)')).toHaveAttribute(
        'placeholder',
        'automatisch aus dem Prompt',
      );
    });
    expect(startBtn).toBeDisabled();
    const promptsInput = screen.getByLabelText(/Prompts/i);
    await user.type(promptsInput, 'Erster Test-Prompt');
    await waitFor(() => expect(startBtn).toBeEnabled());

    // Dateiproblem sperrt Start
    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(await screen.findByText('„bad.zip“: Dateityp nicht unterstützt.')).toBeInTheDocument();
    expect(startBtn).toBeDisabled();

    // Datei entfernen -> wieder frei
    await user.click(screen.getByRole('button', { name: 'Alle entfernen' }));
    await waitFor(() => expect(startBtn).toBeEnabled());

    // 0 Prompts (nur Trenner) -> gesperrt
    await user.clear(promptsInput);
    await user.type(promptsInput, '   \n---\n   ');
    expect(startBtn).toBeDisabled();
  });

  it('startet leer mit Standard-Denktiefe high nur für gemini-4-carbon und sperrt Start ohne Prompt bzw. bei offenem Gespräch', async () => {
    const user = userEvent.setup();
    const conversationDraft = [
      'Einleitung',
      '',
      '[Bisheriger Gesprächsverlauf]',
      '',
      '[Runde 1: Mein Prompt]',
      'Alte Frage',
      '',
      '[Runde 1: Deine Antwort dazu]',
      'Alte Antwort',
      '',
      '[Ende des bisherigen Gesprächsverlaufs]',
      '',
      '[Mein neuer Prompt]',
      '',
    ].join('\n');
    const tauri = setupTauriMocks({
      jobs: [makeJobEntry({ name: 'batches/talk-empty', label: 'Offenes Gespräch' })],
      onInvoke(cmd) {
        if (cmd === 'start_job') return 'lokal/empty-check';
        if (cmd === 'continue_job_conversation') {
          return makeReusedInputs({ prompts_text: conversationDraft, system: '' });
        }
        return undefined;
      },
    });
    render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    const effortSelect = screen.getByLabelText(/^Denktiefe \(Stand/i);
    await waitFor(() => expect(effortSelect).toHaveValue('high'));

    const systemInput = screen.getByLabelText('Systemanweisung (optional)');
    const systemDetails = systemInput.closest('details')!;
    const promptsInput = screen.getByLabelText(/^Prompts$/i);
    expect(systemDetails.open).toBe(false);
    await user.click(systemDetails.querySelector('summary')!);
    expect(systemDetails.open).toBe(true);
    expect(systemInput).toHaveValue('');
    expect(systemInput).toHaveAttribute('placeholder', expect.stringContaining('Optional'));
    expect(promptsInput).toHaveValue('');
    expect(promptsInput).toHaveAttribute('placeholder', expect.stringContaining('Prompt eingeben'));
    expect(startBtn).toBeDisabled();
    expect(screen.getByText('Trage mindestens einen Prompt ein, um zu starten.')).toBeInTheDocument();

    // Auch im Hintergrund-Modus ohne Prompt gesperrt
    await user.selectOptions(screen.getByLabelText('Betriebsart'), 'background');
    expect(screen.getByRole('button', { name: 'Im Hintergrund starten' })).toBeDisabled();
    await user.selectOptions(screen.getByLabelText('Betriebsart'), 'batch');

    // Modell- und Anbieterwechsel
    await user.selectOptions(screen.getByLabelText('Modell'), 'gemini-4-neon');
    await waitFor(() => expect(effortSelect).toHaveValue('Standard'));
    await user.selectOptions(screen.getByLabelText('Modell'), 'gemini-4-carbon');
    await waitFor(() => expect(effortSelect).toHaveValue('high'));

    await user.click(screen.getByRole('button', { name: 'OpenAI' }));
    await waitFor(() => expect(effortSelect).toHaveValue('Standard'));
    await user.click(screen.getByRole('button', { name: 'Claude' }));
    await waitFor(() => expect(effortSelect).toHaveValue('Standard'));
    await user.click(screen.getByRole('button', { name: 'Gemini' }));
    await waitFor(() => expect(effortSelect).toHaveValue('high'));

    // Prompt eingeben -> Start schickt leere Systemanweisung & think: 'high'
    await user.type(promptsInput, 'Erkläre Ownership in Rust.');
    await waitFor(() => expect(startBtn).toBeEnabled());
    await user.click(startBtn);
    await waitFor(() => {
      const startCall = tauri.calls.find((c) => c.cmd === 'start_job');
      expect(startCall?.args?.request).toMatchObject({
        system: '',
        think: 'high',
      });
    });

    // Gespräch fortsetzen ohne Text unter [Mein neuer Prompt] -> gesperrt mit Warnung
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Gespräch fortsetzen' }));
    expect(
      await screen.findByText(/Unter „\[Mein neuer Prompt\]“ fehlt noch dein neuer Prompt \(Prompt 1\)\./),
    ).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Batch starten' })).toBeDisabled();

    await user.type(screen.getByLabelText(/Prompts/i), 'Und wie funktioniert Borrowing?');
    expect(screen.getByRole('button', { name: 'Batch starten' })).toBeEnabled();
    expect(screen.queryByText(/fehlt noch dein neuer Prompt/)).not.toBeInTheDocument();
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
    await user.type(screen.getByLabelText(/Prompts/i), 'Fasse die Kernaussagen zusammen.');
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
    await user.type(screen.getByLabelText(/Prompts/i), 'Status-Test-Prompt');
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

    expect(screen.getByLabelText('Systemanweisung (optional)')).toHaveValue(
      'Benutzerdefinierte Systemregel',
    );
    expect(screen.getByLabelText('Systemanweisung (optional)').closest('details')?.open).toBe(true);
    expect(screen.getByLabelText(/^Prompts$/i)).toHaveValue('Weiterführender Prompt');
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

describe('App – Seitenleiste Auto-Naming & Cross-Provider-Hinweis', () => {
  it('zeigt Defaults mit Gemini-Key und den fehlenden-Key-Hinweis ohne Gemini-Key', async () => {
    const user = userEvent.setup();
    setupTauriMocks({ keyStatuses: defaultKeyStatuses({ gemini: true }) });
    const first = render(App);

    await screen.findByRole('button', { name: 'Batch starten' });
    await waitFor(() => {
      expect(
        screen.queryByText('Ohne Gemini API-Key bekommt jeder neue Eintrag den Standardnamen.'),
      ).not.toBeInTheDocument();
    });
    const namingSummary = screen.getByText('Namen der Einträge').closest('summary')!;
    expect(namingSummary.closest('details')?.open).toBe(false);
    expect(within(namingSummary).getByText('An')).toHaveClass('badge', 'ok');
    await user.click(namingSummary);
    expect(screen.getByRole('checkbox', { name: 'Name aus dem Prompt erzeugen' })).toBeChecked();
    expect(screen.getByLabelText('Modell für die Namen')).toHaveValue('gemini-3.5-flash-lite');
    expect(screen.getByLabelText('Denktiefe für die Namen')).toHaveValue('medium');
    expect(screen.getByLabelText('Name (optional)')).toHaveAttribute(
      'placeholder',
      'automatisch aus dem Prompt',
    );
    first.unmount();

    setupTauriMocks({ keyStatuses: defaultKeyStatuses({ gemini: false, openai: true }) });
    render(App);
    await screen.findByRole('button', { name: 'Batch starten' });
    const missingKeySummary = screen.getByText('Namen der Einträge').closest('summary')!;
    await waitFor(() => {
      expect(within(missingKeySummary).getByText('Key fehlt')).toHaveClass('badge', 'warn');
    });
    await user.click(missingKeySummary);
    expect(
      await screen.findByText('Ohne Gemini API-Key bekommt jeder neue Eintrag den Standardnamen.'),
    ).toBeInTheDocument();
    expect(screen.getByLabelText('Name (optional)')).toHaveAttribute(
      'placeholder',
      expect.stringMatching(/^gemini-\d{8}-\d{4}$/),
    );

    await user.click(screen.getByRole('button', { name: 'OpenAI' }));
    expect(await screen.findByText(/Issue #4/)).toBeInTheDocument();
    expect(screen.queryByText(/geht dafür an Google/)).not.toBeInTheDocument();
  });

  it('zeigt den Cross-Provider-Hinweis nur bei leerem Namen, aktivem Auto-Naming und Gemini-Key', async () => {
    const user = userEvent.setup();
    setupTauriMocks({ keyStatuses: defaultKeyStatuses({ gemini: true }) });
    render(App);

    await screen.findByRole('button', { name: 'Batch starten' });
    await waitFor(() => {
      expect(screen.getByLabelText('Name (optional)')).toHaveAttribute(
        'placeholder',
        'automatisch aus dem Prompt',
      );
    });
    expect(screen.queryByText(/geht dafür an Google/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'OpenAI' }));
    expect(
      await screen.findByText(/Auszug der Prompts.*geht dafür an Google/),
    ).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Claude' }));
    expect(
      await screen.findByText(/Auszug der Prompts.*geht dafür an Google.*Claude-Lauf/),
    ).toBeInTheDocument();

    const labelInput = screen.getByLabelText('Name (optional)');
    await user.type(labelInput, 'Eigener Titel');
    expect(screen.queryByText(/geht dafür an Google/)).not.toBeInTheDocument();

    await user.clear(labelInput);
    expect(screen.getByText(/Auszug der Prompts.*geht dafür an Google/)).toBeInTheDocument();

    await user.click(screen.getByText('Namen der Einträge').closest('summary')!);
    await user.click(screen.getByRole('checkbox', { name: 'Name aus dem Prompt erzeugen' }));
    expect(screen.queryByText(/geht dafür an Google/)).not.toBeInTheDocument();
  });

  it('persistiert Naming-Einstellungen über Anbieterwechsel/Remount und sendet sie in start_job', async () => {
    const user = userEvent.setup();
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true }),
      onInvoke(cmd) {
        if (cmd === 'start_job') return 'lokal/n1';
        return undefined;
      },
    });
    const first = render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    await user.type(screen.getByLabelText(/Prompts/i), 'Naming-Persistenz-Prompt');
    await waitFor(() => expect(startBtn).toBeEnabled());

    // Defaults im start_job-Payload
    await user.click(startBtn);
    await waitFor(() => {
      const firstStart = tauri.calls.find((c) => c.cmd === 'start_job');
      expect(firstStart?.args?.request).toMatchObject({
        auto_name: true,
        name_model: 'gemini-3.5-flash-lite',
        name_think: 'medium',
      });
    });

    await user.click(screen.getByText('Namen der Einträge').closest('summary')!);
    const autoCheckbox = screen.getByRole('checkbox', { name: 'Name aus dem Prompt erzeugen' });
    const nameModelInput = screen.getByLabelText('Modell für die Namen');
    const nameThinkSelect = screen.getByLabelText('Denktiefe für die Namen');

    await user.click(autoCheckbox);
    await user.clear(nameModelInput);
    await user.type(nameModelInput, 'gemini-custom-namer');
    await user.selectOptions(nameThinkSelect, 'low');

    await user.click(screen.getByRole('button', { name: 'OpenAI' }));
    await user.click(screen.getByRole('button', { name: 'Claude' }));
    await user.click(screen.getByRole('button', { name: 'Gemini' }));
    expect(autoCheckbox).not.toBeChecked();
    expect(nameModelInput).toHaveValue('gemini-custom-namer');
    expect(nameThinkSelect).toHaveValue('low');

    await waitFor(() => expect(startBtn).toBeEnabled());
    await user.click(startBtn);
    await waitFor(() => {
      const startCalls = tauri.calls.filter((c) => c.cmd === 'start_job');
      expect(startCalls).toHaveLength(2);
      expect(startCalls[1].args?.request).toMatchObject({
        auto_name: false,
        name_model: 'gemini-custom-namer',
        name_think: 'low',
      });
    });

    // Remount ohne localStorage.clear()
    first.unmount();
    render(App);
    await screen.findByRole('button', { name: 'Batch starten' });
    await user.click(screen.getByText('Namen der Einträge').closest('summary')!);
    expect(screen.getByRole('checkbox', { name: 'Name aus dem Prompt erzeugen' })).not.toBeChecked();
    expect(screen.getByLabelText('Modell für die Namen')).toHaveValue('gemini-custom-namer');
    expect(screen.getByLabelText('Denktiefe für die Namen')).toHaveValue('low');
  });
});

describe('App – job-event (label_chosen)', () => {
  it('zeigt Bestätigung bei erzeugtem Titel, Warnung bei Fehler ohne Startabbruch und ignoriert fremde Events', async () => {
    const user = userEvent.setup();
    let seq = 0;
    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'start_job') {
          seq += 1;
          return `lokal/p${seq}`;
        }
        return undefined;
      },
    });
    render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    await user.type(screen.getByLabelText(/Prompts/i), 'Label-Chosen-Prompt');
    await waitFor(() => expect(startBtn).toBeEnabled());

    // Erster Start: Titel erzeugt
    await user.click(startBtn);
    await waitFor(() => expect(tauri.listenerCount('job-event')).toBe(1));
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'batches/r1',
      previous_name: 'lokal/p1',
      label: 'Kernaussagen & Risiken',
      generated: true,
      warning: null,
    });
    const okNotice = await screen.findByText(
      'Job gestartet. Name aus dem Prompt erzeugt: „Kernaussagen & Risiken“. Im Tab „Jobs & Ergebnisse“ lässt er sich ändern.',
    );
    expect(okNotice).toHaveClass('notice', 'ok');

    // Fremdes label_chosen-Event darf submitStatus nicht überschreiben
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'batches/fremd',
      previous_name: null,
      label: 'Fremder Lauf',
      generated: true,
      warning: null,
    });
    expect(screen.queryByText(/Fremder Lauf/)).not.toBeInTheDocument();
    expect(okNotice).toBeInTheDocument();

    // Zweiter Start: Naming-Fehler liefert Warnung ohne Startabbruch
    await user.click(startBtn);
    await waitFor(() => {
      expect(tauri.calls.filter((c) => c.cmd === 'start_job')).toHaveLength(2);
    });
    const fallbackJob = makeJobEntry({
      name: 'batches/r2',
      label: 'gemini-20261221-1200',
      status: 'running',
      rows: [],
    });
    tauri.setJobs([fallbackJob]);
    tauri.emitJobEvent({
      kind: 'updated',
      name: 'batches/r2',
      previous_name: 'lokal/p2',
      status: 'running',
    });
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'batches/r2',
      previous_name: 'lokal/p2',
      label: 'gemini-20261221-1200',
      generated: false,
      warning: 'Der Name ließ sich nicht aus dem Prompt erzeugen (429 Quota).',
    });

    const warnNotice = await screen.findByText(
      /Der Name ließ sich nicht aus dem Prompt erzeugen \(429 Quota\)\. Der Eintrag heißt „gemini-20261221-1200“\./,
    );
    expect(warnNotice).toHaveClass('notice', 'warn');

    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    expect(await screen.findByRole('heading', { name: 'gemini-20261221-1200' })).toBeInTheDocument();
  });
});

describe('App – Verlauf bearbeiten (Inline-Editor & nachträgliches Auto-Naming)', () => {
  it('speichert Titel/Beschreibung, behält alten Titel bei Leerwert, entfernt Beschreibung und zeigt Fehler', async () => {
    const user = userEvent.setup();
    let jobs: JobEntry[] = [
      makeJobEntry({
        name: 'batches/edit-1',
        label: 'Ursprungstitel',
        description: null,
      }),
    ];
    let failUpdate = false;
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true }),
      onInvoke(cmd, args) {
        if (cmd === 'list_jobs') {
          return jobs.filter((j) => matchesSearch(j, String(args?.search ?? '')));
        }
        if (cmd === 'update_job_details') {
          if (failUpdate) throw new Error('Speichern fehlgeschlagen');
          const labelArg = String(args?.label ?? '').trim();
          const descArg = String(args?.description ?? '').trim();
          jobs = jobs.map((j) =>
            j.name === args?.name
              ? {
                  ...j,
                  label: labelArg || j.label,
                  description: descArg || null,
                }
              : j,
          );
          return jobs.find((j) => j.name === args?.name);
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Name und Beschreibung' }));

    await user.clear(screen.getByLabelText('Name'));
    await user.type(screen.getByLabelText('Name'), 'Neuer Titel');
    await user.type(screen.getByLabelText('Beschreibung (optional)'), 'Wichtige Notiz');
    await user.click(screen.getByRole('button', { name: 'Speichern' }));

    expect(await screen.findByText('Name und Beschreibung gespeichert.')).toHaveClass(
      'notice',
      'ok',
    );
    expect(screen.getByRole('heading', { name: 'Neuer Titel' })).toBeInTheDocument();
    expect(screen.getByText('Wichtige Notiz')).toBeInTheDocument();
    expect(tauri.calls).toContainEqual({
      cmd: 'update_job_details',
      args: { name: 'batches/edit-1', label: 'Neuer Titel', description: 'Wichtige Notiz' },
    });

    // Leerer Titel behält alten Wert, geleerte Beschreibung wird entfernt
    await user.clear(screen.getByLabelText('Name'));
    await user.type(screen.getByLabelText('Name'), '   ');
    await user.clear(screen.getByLabelText('Beschreibung (optional)'));
    await user.click(screen.getByRole('button', { name: 'Speichern' }));

    await waitFor(() => {
      expect(screen.queryByText('Wichtige Notiz')).not.toBeInTheDocument();
    });
    expect(screen.getByRole('heading', { name: 'Neuer Titel' })).toBeInTheDocument();

    // Fehlerpfad
    failUpdate = true;
    await user.clear(screen.getByLabelText('Name'));
    await user.type(screen.getByLabelText('Name'), 'Kaputter Versuch');
    await user.click(screen.getByRole('button', { name: 'Speichern' }));
    expect(await screen.findByText(/Speichern fehlgeschlagen/)).toHaveClass('notice', 'err');
    expect(screen.getByRole('heading', { name: 'Neuer Titel' })).toBeInTheDocument();
  });

  it('deaktiviert „Name aus dem Prompt erzeugen“ ohne Gemini-Key und behandelt Fehler/Erfolg mit Sidebar-Einstellungen', async () => {
    const user = userEvent.setup();
    setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: false }),
      jobs: [makeJobEntry({ name: 'batches/gen-1', label: 'Alter Titel' })],
    });
    const withoutKey = render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Name und Beschreibung' }));
    expect(screen.getByRole('button', { name: 'Name aus dem Prompt erzeugen' })).toBeDisabled();
    withoutKey.unmount();

    let jobs: JobEntry[] = [
      makeJobEntry({
        name: 'batches/gen-1',
        label: 'Alter Titel',
        description: 'Erhaltene Notiz',
      }),
    ];
    let failGenerate = true;
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true }),
      onInvoke(cmd, args) {
        if (cmd === 'list_jobs') {
          return jobs.filter((j) => matchesSearch(j, String(args?.search ?? '')));
        }
        if (cmd === 'generate_job_label') {
          if (failGenerate) throw new Error('429 Quota');
          jobs = jobs.map((j) =>
            j.name === args?.name ? { ...j, label: 'Automatischer Titel' } : j,
          );
          return jobs.find((j) => j.name === args?.name);
        }
        return undefined;
      },
    });
    render(App);

    await user.click((await screen.findByText('Namen der Einträge')).closest('summary')!);
    const nameModelInput = await screen.findByLabelText('Modell für die Namen');
    await user.clear(nameModelInput);
    await user.type(nameModelInput, 'gemini-custom-namer');
    await user.selectOptions(screen.getByLabelText('Denktiefe für die Namen'), 'low');

    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Name und Beschreibung' }));

    const generateBtn = screen.getByRole('button', { name: 'Name aus dem Prompt erzeugen' });
    await user.click(generateBtn);
    expect(await screen.findByText(/429 Quota/)).toHaveClass('notice', 'warn');
    expect(screen.getByRole('heading', { name: 'Alter Titel' })).toBeInTheDocument();

    failGenerate = false;
    await user.click(generateBtn);
    expect(
      await screen.findByText('Name aus dem Prompt erzeugt: „Automatischer Titel“.'),
    ).toHaveClass('notice', 'ok');
    expect(screen.getByRole('heading', { name: 'Automatischer Titel' })).toBeInTheDocument();
    expect(screen.getByText('Erhaltene Notiz')).toBeInTheDocument();
    expect(tauri.calls).toContainEqual({
      cmd: 'generate_job_label',
      args: { name: 'batches/gen-1', nameModel: 'gemini-custom-namer', nameThink: 'low' },
    });
  });
});

describe('App – Verlaufssuche', () => {
  it('zeigt Trefferzähler, Leer-Zustand ohne Demo-Job und hält umbenannte/neue Einträge sichtbar', async () => {
    const user = userEvent.setup();
    let jobs: JobEntry[] = [
      makeJobEntry({
        name: 'batches/alpha',
        label: 'Alpha Analyse',
        prompts: { 'prompt-1': 'Risiken bewerten' },
      }),
      makeJobEntry({
        name: 'batches/beta',
        label: 'Beta Bericht',
        description: 'Quartalszahlen',
      }),
    ];
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true }),
      onInvoke(cmd, args) {
        if (cmd === 'list_jobs') {
          return jobs.filter((j) => matchesSearch(j, String(args?.search ?? '')));
        }
        if (cmd === 'update_job_details') {
          jobs = jobs.map((j) =>
            j.name === args?.name ? { ...j, label: String(args?.label ?? '').trim() || j.label } : j,
          );
          return jobs.find((j) => j.name === args?.name);
        }
        if (cmd === 'generate_job_label') {
          jobs = jobs.map((j) => (j.name === args?.name ? { ...j, label: 'Delta Titel' } : j));
          return jobs.find((j) => j.name === args?.name);
        }
        if (cmd === 'start_job') {
          const placeholder = makeJobEntry({
            name: 'lokal/p-search',
            label: 'Startlauf',
            status: 'submitting',
            rows: [],
          });
          jobs = [placeholder, ...jobs];
          return placeholder.name;
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    const searchInput = await screen.findByPlaceholderText('Verlauf durchsuchen…');
    expect(await screen.findByRole('heading', { name: 'Alpha Analyse' })).toBeInTheDocument();

    // Prompt-Suche mit Trefferzähler
    await user.type(searchInput, 'Risiken');
    expect(await screen.findByText('Treffer: 1 von 2 Einträgen.')).toBeInTheDocument();
    expect(tauri.calls).toContainEqual({ cmd: 'list_jobs', args: { search: 'Risiken' } });
    expect(screen.getByRole('button', { name: /Alpha Analyse/ })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Beta Bericht/ })).not.toBeInTheDocument();

    // Leer-Zustand ohne Demo-Job
    await user.clear(searchInput);
    await user.type(searchInput, 'unauffindbar');
    expect(await screen.findByText('Treffer: 0 von 2 Einträgen.')).toBeInTheDocument();
    expect(screen.getAllByText(/Kein Eintrag passt zu „unauffindbar“\./).length).toBeGreaterThan(0);
    expect(
      screen.queryByText('Vorschau: Rich-Markdown & Artefakt-Karten'),
    ).not.toBeInTheDocument();

    // Suche zurücksetzen
    await user.click(screen.getByRole('button', { name: 'Suche zurücksetzen' }));
    expect(searchInput).toHaveValue('');
    expect(tauri.calls).toContainEqual({ cmd: 'list_jobs', args: { search: '' } });
    expect(await screen.findByRole('button', { name: /Beta Bericht/ })).toBeInTheDocument();
    expect(screen.queryByText(/^Treffer:/)).not.toBeInTheDocument();

    // Umbenannter Eintrag bleibt trotz aktiver Suche sichtbar (ID batches/alpha enthält „Analyse“ nicht)
    await user.type(searchInput, 'Analyse');
    expect(await screen.findByText('Treffer: 1 von 2 Einträgen.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Name und Beschreibung' }));
    await user.clear(screen.getByLabelText('Name'));
    await user.type(screen.getByLabelText('Name'), 'Gamma Ergebnis');
    await user.click(screen.getByRole('button', { name: 'Speichern' }));
    await waitFor(() => {
      expect(searchInput).toHaveValue('');
    });
    expect(screen.getByRole('heading', { name: 'Gamma Ergebnis' })).toBeInTheDocument();

    // Auch nach generate_job_label bleibt der Eintrag trotz aktiver Suche sichtbar
    await user.type(searchInput, 'Gamma');
    expect(await screen.findByText('Treffer: 1 von 2 Einträgen.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Name aus dem Prompt erzeugen' }));
    await waitFor(() => {
      expect(searchInput).toHaveValue('');
    });
    expect(screen.getByRole('heading', { name: 'Delta Titel' })).toBeInTheDocument();

    // Neuer Eintrag (Platzhalter -> running) bleibt trotz aktiver Suche sichtbar & selektiert
    await user.click(screen.getByRole('button', { name: 'Neue Anfrage' }));
    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    await user.type(screen.getByLabelText(/Prompts/i), 'Such-Test-Prompt');
    await waitFor(() => expect(startBtn).toBeEnabled());
    await user.click(startBtn);

    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    const jobsSearch = await screen.findByPlaceholderText('Verlauf durchsuchen…');
    await user.type(jobsSearch, 'Unpassend');
    expect(await screen.findByText('Treffer: 0 von 3 Einträgen.')).toBeInTheDocument();

    jobs = jobs.map((j) =>
      j.name === 'lokal/p-search'
        ? { ...j, name: 'batches/new-1', label: 'Neuer Job', status: 'running' }
        : j,
    );
    tauri.emitJobEvent({
      kind: 'updated',
      name: 'batches/new-1',
      previous_name: 'lokal/p-search',
      status: 'running',
    });
    await waitFor(() => {
      expect(jobsSearch).toHaveValue('');
    });
    expect(await screen.findByRole('heading', { name: 'Neuer Job' })).toBeInTheDocument();
  });
});

describe('App – Markdown-Export mit JobEntryDto::file_stem (#7 & #21)', () => {
  it('schlägt ${job.file_stem}.md vor und übernimmt Umbenennungen (inkl. Fallback) sofort', async () => {
    const user = userEvent.setup();
    let jobs: JobEntry[] = [
      makeJobEntry({
        name: 'batches/exp-21',
        label: 'Wie geht "A/B": Test?',
        file_stem: 'Wie geht -A-B- Test',
      }),
    ];
    const tauri = setupTauriMocks({
      jobs,
      saveDialogResult: '/tmp/export/ergebnis.md',
      onInvoke(cmd, args) {
        if (cmd === 'list_jobs') return [...jobs];
        if (cmd === 'update_job_details') {
          const nextLabel = String(args?.label ?? '').trim();
          const stem = nextLabel === '...' || nextLabel === '///' ? 'ergebnisse' : 'Neuer Titel';
          jobs = jobs.map((j) => ({ ...j, label: nextLabel, file_stem: stem }));
          return jobs[0];
        }
        if (cmd === 'export_job_markdown') return 128;
        return undefined;
      },
    });
    render(App);

    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    const exportBtn = await screen.findByRole('button', { name: 'Als Markdown exportieren' });
    await user.click(exportBtn);

    expect(saveDialogMock).toHaveBeenLastCalledWith({
      defaultPath: 'Wie geht -A-B- Test.md',
      filters: [{ name: 'Markdown', extensions: ['md'] }],
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'export_job_markdown',
      args: { name: 'batches/exp-21', targetPath: '/tmp/export/ergebnis.md' },
    });
    expect(await screen.findByText('Markdown exportiert: ergebnis.md')).toBeInTheDocument();

    // Nach Umbenennen auf reine Punkte liefert der Export sofort ergebnisse.md
    await user.click(screen.getByRole('button', { name: 'Name und Beschreibung' }));
    const nameInput = screen.getByLabelText('Name');
    await user.clear(nameInput);
    await user.type(nameInput, '...');
    await user.click(screen.getByRole('button', { name: 'Speichern' }));
    expect(await screen.findByText('Name und Beschreibung gespeichert.')).toBeInTheDocument();
    await user.click(exportBtn);

    expect(saveDialogMock).toHaveBeenLastCalledWith({
      defaultPath: 'ergebnisse.md',
      filters: [{ name: 'Markdown', extensions: ['md'] }],
    });
  });
});

describe('App – Live-Chat (Tab-Sync, Streaming, Abbruch & Batch-Übergabe)', () => {
  it('synchronisiert Tab/Betriebsart, puffert frühe Events während Start, streamt und bricht ab', async () => {
    const user = userEvent.setup();
    let resolveStart!: (val: { session_id: string; row_key: string }) => void;
    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'send_live_chat_message') {
          return new Promise((resolve) => {
            resolveStart = resolve;
          });
        }
        if (cmd === 'cancel_live_chat') return true;
        return undefined;
      },
    });
    render(App);

    // Tab „Live-Chat“ <-> Betriebsart
    await user.click(await screen.findByRole('button', { name: 'Live-Chat' }));
    expect(screen.getByLabelText('Betriebsart')).toHaveValue('live_chat');
    await user.click(screen.getByRole('button', { name: 'Neue Anfrage' }));
    expect(screen.getByLabelText('Betriebsart')).toHaveValue('batch');
    await user.selectOptions(screen.getByLabelText('Betriebsart'), 'live_chat');
    expect(await screen.findByRole('heading', { name: 'Live-Chat (Gemini)' })).toBeInTheDocument();

    // Senden mit frühem Event vor Abschluss von send_live_chat_message
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Hallo Stream');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => expect(tauri.listenerCount('live-chat-event')).toBe(1));

    tauri.emitLiveChatEvent({
      kind: 'thinking_delta',
      session_id: 'live/s-1',
      row_key: 'prompt-1',
      text: 'Früher Gedanke',
    });
    tauri.emitLiveChatEvent({
      kind: 'text_delta',
      session_id: 'live/s-1',
      row_key: 'prompt-1',
      text: 'Früher Text',
    });
    resolveStart({ session_id: 'live/s-1', row_key: 'prompt-1' });

    expect(await screen.findByText('Früher Gedanke')).toBeInTheDocument();
    expect(await screen.findByText('Früher Text')).toBeInTheDocument();

    // Abbruch während aktivem Stream
    await user.click(screen.getByRole('button', { name: 'Abbrechen' }));
    expect(tauri.calls).toContainEqual({
      cmd: 'cancel_live_chat',
      args: { sessionId: 'live/s-1' },
    });
    tauri.emitLiveChatEvent({
      kind: 'cancelled',
      session_id: 'live/s-1',
      row_key: 'prompt-1',
      row: {
        key: 'prompt-1',
        prompt: 'Hallo Stream',
        text: 'Früher Text',
        thinking: 'Früher Gedanke',
        model: 'gemini-4-carbon',
        finish: 'CANCELLED',
        finish_notice: null,
        usage: { input: 0, cached: 0, thinking: 0, output: 0, tool: 0 },
        error: null,
        secs: 1,
        files: [],
      },
    });
    expect(await screen.findByText(/Antwort abgebrochen/)).toBeInTheDocument();
  });

  it('startet Live-Chat aus Batch-Antwort und öffnet gespeicherten Live-Chat aus dem Verlauf', async () => {
    const user = userEvent.setup();
    const batchJob = makeJobEntry({ name: 'batches/b-1', label: 'Batch Quelle' });
    const storedLive = makeJobEntry({
      name: 'live/saved-1',
      mode: 'live_chat',
      label: 'Gespeicherter Chat',
      rows: [
        {
          key: 'prompt-1',
          prompt: 'Vorherige Frage',
          text: 'Vorherige Antwort',
          thinking: 'Alter Gedanke',
          model: 'gemini-4-carbon',
          finish: 'STOP',
          finish_notice: null,
          usage: { input: 5, cached: 0, thinking: 2, output: 8, tool: 0 },
          error: null,
          secs: 1,
          files: [],
        },
      ],
    });
    const tauri = setupTauriMocks({
      jobs: [batchJob, storedLive],
      onInvoke(cmd, args) {
        if (cmd === 'prepare_live_chat_from_row') {
          return {
            provider: 'gemini',
            model: 'gemini-4-carbon',
            label: 'Chat: Batch Quelle',
            system: 'Kurz',
            think: 'medium',
            max_out: 32768,
            file_paths: [],
            missing_files: [],
            turns: [{ prompt: 'Erkläre Rust kurz.', text: 'Rust ist sicher.', thinking: null, model: 'gemini-4-carbon' }],
            note: 'Live-Chat aus „Batch Quelle“ vorbereitet (1 Runde(n)).',
          };
        }
        if (cmd === 'get_job' && args?.name === 'live/saved-1') {
          return storedLive;
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Live-Chat starten' }));

    expect(tauri.calls).toContainEqual({
      cmd: 'prepare_live_chat_from_row',
      args: { name: 'batches/b-1', rowKey: 'prompt-1' },
    });
    expect(await screen.findByText(/Vorbereitet \(wird beim Senden gespeichert\)/)).toBeInTheDocument();
    expect(screen.getByText('Rust ist sicher.')).toBeInTheDocument();

    // Gespeicherten Live-Chat aus dem Verlauf öffnen
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(screen.getByRole('button', { name: /Gespeicherter Chat/ }));
    await user.click(await screen.findByRole('button', { name: 'Im Live-Chat öffnen' }));
    expect(await screen.findByText('Vorherige Antwort')).toBeInTheDocument();
    expect(screen.getByText('Gespeichert')).toBeInTheDocument();
  });

  it('sendet Auto-Naming-Optionen, puffert frühes label_chosen und aktualisiert den Titel live', async () => {
    const user = userEvent.setup();
    let resolveStart!: (val: { session_id: string; row_key: string }) => void;
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true }),
      onInvoke(cmd) {
        if (cmd === 'send_live_chat_message') {
          return new Promise((resolve) => {
            resolveStart = resolve;
          });
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Live-Chat' }));
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Was ist Rust?');
    await user.click(screen.getByRole('button', { name: 'Senden' }));

    await waitFor(() => {
      const call = tauri.calls.find((c) => c.cmd === 'send_live_chat_message');
      expect(call?.args?.request).toMatchObject({
        auto_name: true,
        name_model: 'gemini-3.5-flash-lite',
        name_think: 'medium',
      });
    });

    // Frühes label_chosen während send_live_chat_message wird gepuffert
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'live/an-1',
      previous_name: null,
      label: 'Rust kurz erklärt',
      generated: true,
      warning: null,
    });
    resolveStart({ session_id: 'live/an-1', row_key: 'prompt-1' });

    expect(await screen.findByText('Rust kurz erklärt')).toBeInTheDocument();
    expect(
      await screen.findByText('Chat-Name aus dem ersten Prompt erzeugt: „Rust kurz erklärt“.'),
    ).toBeInTheDocument();

    // Warnungsfall für den aktuellen Chat bleibt sichtbar
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'live/an-1',
      previous_name: null,
      label: 'Rust kurz erklärt',
      generated: false,
      warning: 'Quota voll.',
    });
    expect(await screen.findByText(/Quota voll\./)).toHaveClass('notice', 'warn');
  });

  it('wiederholt die letzte Runde (inkl. Fehler-Rollback) und exportiert Markdown via get_job-Fallback', async () => {
    const user = userEvent.setup();
    const savedLive = makeJobEntry({
      name: 'live/retry-ui',
      mode: 'live_chat',
      label: 'Retry Chat',
      file_stem: 'Retry Chat',
      rows: [
        {
          key: 'prompt-1',
          prompt: 'Erkläre Retry',
          text: 'Alte Antwort',
          thinking: null,
          model: 'gemini-4-carbon',
          finish: 'CANCELLED',
          finish_notice: null,
          usage: { input: 10, cached: 0, thinking: 0, output: 5, tool: 0 },
          error: null,
          secs: 1,
          files: [],
        },
      ],
    });
    let failRetry = true;
    const tauri = setupTauriMocks({
      jobs: [],
      saveDialogResult: '/tmp/export/retry-chat.md',
      onInvoke(cmd, args) {
        if (cmd === 'list_jobs') {
          return args?.search === 'unbekannt' ? [] : [savedLive];
        }
        if (cmd === 'get_job' && args?.name === 'live/retry-ui') return savedLive;
        if (cmd === 'retry_live_chat_turn') {
          if (failRetry) throw new Error('Provider überlastet');
          return { session_id: 'live/retry-ui', row_key: 'prompt-1' };
        }
        if (cmd === 'export_job_markdown') return 64;
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Im Live-Chat öffnen' }));
    expect(await screen.findByText('Alte Antwort')).toBeInTheDocument();

    // Fehler bei Retry stellt vorherige Antwort wieder her
    await user.click(screen.getByRole('button', { name: 'Antwort neu generieren' }));
    expect(await screen.findByText(/Provider überlastet/)).toHaveClass('notice', 'err');
    expect(screen.getByText('Alte Antwort')).toBeInTheDocument();

    // Erfolgreicher Retry
    failRetry = false;
    await user.click(screen.getByRole('button', { name: 'Antwort neu generieren' }));
    await waitFor(() => {
      expect(tauri.calls.filter((c) => c.cmd === 'retry_live_chat_turn')).toHaveLength(2);
    });
    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: 'live/retry-ui',
      row_key: 'prompt-1',
      row: {
        ...savedLive.rows[0],
        text: 'Neue Antwort',
        finish: 'STOP',
      },
    });
    expect(await screen.findByText('Neue Antwort')).toBeInTheDocument();

    // Direkter Markdown-Export nutzt get_job-Fallback, falls Chat nicht in storedJobs liegt
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    const searchInput = await screen.findByPlaceholderText('Verlauf durchsuchen…');
    await user.type(searchInput, 'unbekannt');
    await waitFor(() => {
      expect(screen.getAllByText(/Kein Eintrag passt zu „unbekannt“/).length).toBeGreaterThan(0);
    });
    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    const getJobCallsBefore = tauri.calls.filter((c) => c.cmd === 'get_job').length;
    await user.click(screen.getByRole('button', { name: 'Als Markdown exportieren' }));

    await waitFor(() => {
      expect(tauri.calls.filter((c) => c.cmd === 'get_job').length).toBeGreaterThan(
        getJobCallsBefore,
      );
    });
    expect(saveDialogMock).toHaveBeenLastCalledWith({
      defaultPath: 'Retry Chat.md',
      filters: [{ name: 'Markdown', extensions: ['md'] }],
    });
    expect(await screen.findByText('Markdown exportiert: retry-chat.md')).toBeInTheDocument();
  });

  it('sendet Cache-/Code-Flags, lädt sie aus Seed/Verlauf und rendert Live-Chat-Artefakte direkt nach Stream-Ende', async () => {
    const user = userEvent.setup();
    const savedClaude = makeJobEntry({
      name: 'live/claude-art',
      provider: 'claude',
      mode: 'live_chat',
      model: 'claude-fable-5-2',
      label: 'Claude Artefakte',
      cache: true,
      code: true,
      rows: [
        {
          key: 'prompt-1',
          prompt: 'Erstelle Excel',
          text: 'Erledigt.',
          thinking: null,
          model: 'claude-fable-5-2',
          finish: 'STOP',
          finish_notice: null,
          usage: { input: 50, cached: 0, thinking: 0, output: 10, tool: 0 },
          error: null,
          secs: 2,
          files: [],
        },
      ],
    });
    const batchJob = makeJobEntry({
      name: 'batches/with-flags',
      provider: 'gemini',
      cache: false,
      code: true,
    });
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true, claude: true }),
      jobs: [savedClaude, batchJob],
      onInvoke(cmd, args) {
        if (cmd === 'send_live_chat_message') {
          return { session_id: 'live/claude-art', row_key: 'prompt-2' };
        }
        if (cmd === 'retry_live_chat_turn') {
          return { session_id: 'live/claude-art', row_key: 'prompt-2' };
        }
        if (cmd === 'get_job' && args?.name === 'live/claude-art') return savedClaude;
        if (cmd === 'prepare_live_chat_from_row') {
          return {
            provider: 'gemini',
            model: 'gemini-4-carbon',
            label: 'Chat: Seed Flags',
            system: '',
            think: 'high',
            max_out: 32768,
            cache: false,
            code: true,
            file_paths: [],
            missing_files: [],
            turns: [{ prompt: 'P', text: 'A', thinking: null, model: 'gemini-4-carbon' }],
            note: 'Vorbereitet',
          };
        }
        return undefined;
      },
    });
    render(App);

    // Gespeicherten Claude-Live-Chat mit cache=true, code=true öffnen
    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(screen.getByRole('button', { name: /Claude Artefakte/ }));
    await user.click(await screen.findByRole('button', { name: 'Im Live-Chat öffnen' }));
    expect(await screen.findByText(/Cache \(1h\) · Code-Ausführung/)).toBeInTheDocument();

    // Senden übergibt cache/code, abgeschlossenes Event zeigt Artefakt sofort
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Noch ein Diagramm');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => {
      const sendCall = tauri.calls.find((c) => c.cmd === 'send_live_chat_message');
      expect(sendCall?.args?.request).toMatchObject({ cache: true, code: true });
    });

    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: 'live/claude-art',
      row_key: 'prompt-2',
      row: {
        key: 'prompt-2',
        prompt: 'Noch ein Diagramm',
        text: 'Hier ist die Datei.',
        thinking: null,
        model: 'claude-fable-5-2',
        finish: 'STOP',
        finish_notice: null,
        usage: { input: 60, cached: 50, thinking: 0, output: 15, tool: 0 },
        error: null,
        secs: 3,
        files: [
          {
            id: 'f-live-1',
            name: 'auswertung.xlsx',
            path: 'artifacts/live/claude-art/prompt-2/f-live-1/auswertung.xlsx',
            size: 2048,
            error: null,
          },
        ],
      },
    });
    expect(await screen.findByText('auswertung.xlsx')).toBeInTheDocument();
    expect(screen.getByText('Excel')).toBeInTheDocument();

    // Retry übergibt ebenfalls cache/code
    await user.click(screen.getByRole('button', { name: 'Antwort neu generieren' }));
    await waitFor(() => {
      const retryCall = tauri.calls.find((c) => c.cmd === 'retry_live_chat_turn');
      expect(retryCall?.args?.request).toMatchObject({ cache: true, code: true });
    });
    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: 'live/claude-art',
      row_key: 'prompt-2',
      row: {
        key: 'prompt-2',
        prompt: 'Noch ein Diagramm',
        text: 'Retry ok.',
        thinking: null,
        model: 'claude-fable-5-2',
        finish: 'STOP',
        finish_notice: null,
        usage: { input: 60, cached: 50, thinking: 0, output: 15, tool: 0 },
        error: null,
        secs: 1,
        files: [],
      },
    });
    expect(await screen.findByText('Retry ok.')).toBeInTheDocument();

    // Seed aus Batch-Antwort übernimmt code=true
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(screen.getByRole('button', { name: /Testlauf/ }));
    await user.click(await screen.findByRole('button', { name: 'Live-Chat starten' }));
    expect(await screen.findByText(/Denktiefe: high · Code-Ausführung/)).toBeInTheDocument();
  });

  it('lädt fehlgeschlagene Claude-Artefakte im Live-Chat und in „Jobs & Ergebnisse“ synchron nach', async () => {
    const user = userEvent.setup();
    const failedImg = {
      id: 'f-img',
      name: 'plot.png',
      path: null,
      size: null,
      error: 'HTTP 500: Timeout',
    };
    const failedPdf = {
      id: 'f-pdf',
      name: 'bericht.pdf',
      path: null,
      size: null,
      error: 'HTTP 500: Kurzzeitfehler',
    };
    const sibling = {
      id: 'f-sib',
      name: 'notiz.txt',
      path: 'artifacts/live/cl-retry/prompt-1/f-sib/notiz.txt',
      size: 12,
      error: null,
    };
    const healedImg = {
      id: 'f-img',
      name: 'plot.png',
      path: 'artifacts/live/cl-retry/prompt-1/f-img/plot.png',
      size: 2048,
      error: null,
    };
    const healedPdf = {
      id: 'f-pdf',
      name: 'bericht.pdf',
      path: 'artifacts/live/cl-retry/prompt-1/f-pdf/bericht.pdf',
      size: 4096,
      error: null,
    };
    const savedClaude = makeJobEntry({
      name: 'live/cl-retry',
      provider: 'claude',
      mode: 'live_chat',
      model: 'claude-fable-5-2',
      label: 'Claude Retry Chat',
      cache: true,
      code: true,
      rows: [
        {
          key: 'prompt-1',
          prompt: 'Erstelle Dateien',
          text: 'Antwort bleibt gleich.',
          thinking: null,
          model: 'claude-fable-5-2',
          finish: 'STOP',
          finish_notice: null,
          usage: { input: 50, cached: 0, thinking: 0, output: 10, tool: 0 },
          error: null,
          secs: 2,
          files: [failedImg, failedPdf, sibling],
        },
      ],
    });
    const origCreate = URL.createObjectURL;
    const origRevoke = URL.revokeObjectURL;
    Object.defineProperty(URL, 'createObjectURL', {
      configurable: true,
      value: () => 'blob:app-retry-img',
    });
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true,
      value: () => {},
    });
    try {
      const tauri = setupTauriMocks({
        keyStatuses: defaultKeyStatuses({ claude: true }),
        jobs: [savedClaude],
        onInvoke(cmd, args) {
          if (cmd === 'get_job' && args?.name === 'live/cl-retry') return savedClaude;
          if (cmd === 'retry_artifact_download' && args?.fileId === 'f-img') return healedImg;
          if (cmd === 'retry_artifact_download' && args?.fileId === 'f-pdf') return healedPdf;
          if (cmd === 'read_artifact_preview' && args?.fileId === 'f-img') {
            return {
              name: 'plot.png',
              kind: 'image',
              mime_type: 'image/png',
              size: 3,
              data_base64: btoa('PNG'),
            };
          }
          return undefined;
        },
      });
      render(App);

      await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
      await user.click(await screen.findByRole('button', { name: 'Im Live-Chat öffnen' }));
      expect(await screen.findByText('Antwort bleibt gleich.')).toBeInTheDocument();

      const retryBtns = screen.getAllByRole('button', { name: 'Erneut herunterladen' });
      expect(retryBtns).toHaveLength(2);
      await user.click(retryBtns[0]);
      expect(await screen.findByRole('img', { name: 'plot.png' })).toHaveAttribute(
        'src',
        'blob:app-retry-img',
      );
      expect(screen.getByText('notiz.txt')).toBeInTheDocument();
      expect(screen.getByText('Antwort bleibt gleich.')).toBeInTheDocument();

      // Synchron in „Jobs & Ergebnisse“ sichtbar; dort PDF nachladen
      await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
      expect(await screen.findByRole('img', { name: 'plot.png' })).toBeInTheDocument();
      await user.click(screen.getByRole('button', { name: 'Erneut herunterladen' }));
      expect(await screen.findByRole('button', { name: 'Schnellansicht' })).toBeEnabled();

      // Synchron zurück im Live-Chat sichtbar
      await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
      expect(await screen.findByRole('button', { name: 'Schnellansicht' })).toBeEnabled();
      expect(tauri.calls.filter((c) => c.cmd === 'retry_artifact_download')).toHaveLength(2);
    } finally {
      Object.defineProperty(URL, 'createObjectURL', { configurable: true, value: origCreate });
      Object.defineProperty(URL, 'revokeObjectURL', { configurable: true, value: origRevoke });
    }
  });

  it('validiert .xlsx beim Umschalten der Claude-Code-Ausführung im Live-Chat neu', async () => {
    const user = userEvent.setup();
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ claude: true }),
      dialogResult: ['/tmp/umsatz.xlsx'],
      onInvoke(cmd, args) {
        if (cmd === 'validate_files') {
          const filenames = (args?.filenames as string[]) ?? [];
          const codeExec = Boolean(args?.codeExecution);
          if (args?.provider === 'claude' && filenames.includes('umsatz.xlsx') && !codeExec) {
            return ['„umsatz.xlsx“: .xlsx-Dateien nimmt Claude ohne Code-Ausführung nicht an.'];
          }
          return [];
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Claude' }));
    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    await user.click(screen.getByText('Dateien, Systemanweisung & Optionen').closest('summary')!);
    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));

    expect(
      await screen.findByText(/umsatz\.xlsx.*ohne Code-Ausführung nicht an/),
    ).toBeInTheDocument();
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Werte Umsatz aus');
    const sendBtn = screen.getByRole('button', { name: 'Senden' });
    expect(sendBtn).toBeDisabled();

    // Code-Ausführung aktivieren -> erneute Validierung mit codeExecution: true -> Senden aktiv
    await user.click(screen.getByRole('checkbox', { name: /Dateien erzeugen lassen/ }));
    await waitFor(() => expect(sendBtn).toBeEnabled());
    expect(
      screen.getByText(/1 Analysedatei\(en\) für Sandbox-Upload erkannt:/),
    ).toBeInTheDocument();
    expect(tauri.calls).toContainEqual({
      cmd: 'validate_files',
      args: { provider: 'claude', filenames: ['umsatz.xlsx'], codeExecution: true },
    });

    // Deaktivieren -> wieder gesperrt
    await user.click(screen.getByRole('checkbox', { name: /Dateien erzeugen lassen/ }));
    await waitFor(() => expect(sendBtn).toBeDisabled());
    expect(
      await screen.findByText(/umsatz\.xlsx.*ohne Code-Ausführung nicht an/),
    ).toBeInTheDocument();
  });

  it('prüft per Google Drive importierte Dateien in „Neue Anfrage“ und „Live-Chat“ mit derselben Validierung', async () => {
    const user = userEvent.setup();
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ claude: true, gemini: true }),
      onInvoke(cmd, args) {
        if (cmd === 'drive_status') {
          return {
            credentials_configured: true,
            credentials_source: 'file' as const,
            embedded_credentials_available: false,
            custom_credentials_present: true,
            credentials_path: '/home/test/.config/ai-batch-rusty-ui/credentials.json',
            credentials_error: null,
            connected: true,
            token_expired: false,
          };
        }
        if (cmd === 'drive_list_files') {
          return [
            {
              id: '1DriveBadZip12',
              name: 'archiv.zip',
              mime_type: 'application/zip',
              kind: 'other',
              modified_time: null,
              size: 10,
              will_export_as_pdf: false,
            },
          ];
        }
        if (cmd === 'drive_import_files') {
          return {
            imported: [
              {
                file_id: '1DriveBadZip12',
                name: 'archiv.zip',
                local_path: '/tmp/drive-imports/1DriveBadZip12/archiv.zip',
                mime_type: 'application/zip',
                exported_as_pdf: false,
                size: 10,
              },
            ],
            errors: [],
          };
        }
        if (cmd === 'validate_files') {
          const filenames = (args?.filenames as string[]) ?? [];
          return filenames.includes('archiv.zip')
            ? ['„archiv.zip“: Der Dateityp .zip wird nicht unterstützt.']
            : [];
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Aus Google Drive…' }));
    await user.click(await screen.findByRole('checkbox', { name: /archiv\.zip/ }));
    await user.click(screen.getByRole('button', { name: 'Auswahl hinzufügen (1)' }));
    expect(
      await screen.findByText('„archiv.zip“: Der Dateityp .zip wird nicht unterstützt.'),
    ).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Batch starten' })).toBeDisabled();

    // Live-Chat nutzt denselben FilePicker und dieselbe Validierung
    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    await user.click(screen.getByText('Dateien, Systemanweisung & Optionen').closest('summary')!);
    expect(
      await screen.findByText('„archiv.zip“: Der Dateityp .zip wird nicht unterstützt.'),
    ).toBeInTheDocument();
    expect(tauri.calls).toContainEqual({
      cmd: 'validate_files',
      args: { provider: 'gemini', filenames: ['archiv.zip'], codeExecution: false },
    });
  });
});

describe('App – Hinweistext-Lebenszyklus im Tab „Neue Anfrage“ (#114)', () => {
  async function startMockJob(
    user: ReturnType<typeof userEvent.setup>,
    tauri: ReturnType<typeof setupTauriMocks>,
    placeholder: string,
  ) {
    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    const promptsInput = screen.getByLabelText(/^Prompts$/i);
    if (!(promptsInput as HTMLTextAreaElement).value) {
      await user.type(promptsInput, 'Basis-Prompt');
    }
    await waitFor(() => expect(startBtn).toBeEnabled());
    await user.click(startBtn);
    await waitFor(() => expect(tauri.listenerCount('job-event')).toBe(1));
    expect(
      await screen.findByText(/Job gestartet\. Der Status wird alle 10 Sekunden/),
    ).toBeInTheDocument();
    return placeholder;
  }

  it('blendet den Start-Hinweis bei jeder Eingabe- oder Optionsänderung aus und ignoriert verspätetes label_chosen', async () => {
    const user = userEvent.setup();
    let seq = 0;
    const tauri = setupTauriMocks({
      dialogResult: ['/tmp/anhang.pdf'],
      onInvoke(cmd) {
        if (cmd === 'start_job') {
          seq += 1;
          return `lokal/life-${seq}`;
        }
        return undefined;
      },
    });
    render(App);

    const startMsg = /Job gestartet\. Der Status wird alle 10 Sekunden/;

    // Prompttext
    await startMockJob(user, tauri, 'lokal/life-1');
    await user.type(screen.getByLabelText(/^Prompts$/i), ' Zusatz');
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Verspätetes label_chosen nach Entwurfsänderung darf keinen Hinweis zurückbringen
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'batches/late-1',
      previous_name: 'lokal/life-1',
      label: 'Verspäteter Name',
      generated: true,
      warning: null,
    });
    expect(screen.queryByText(/Verspäteter Name/)).not.toBeInTheDocument();

    // Systemanweisung
    await startMockJob(user, tauri, 'lokal/life-2');
    const systemDetails = screen.getByLabelText('Systemanweisung (optional)').closest('details')!;
    await user.click(systemDetails.querySelector('summary')!);
    await user.type(screen.getByLabelText('Systemanweisung (optional)'), 'Antworte knapp');
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Anhänge hinzufügen & entfernen
    await startMockJob(user, tauri, 'lokal/life-3');
    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    await startMockJob(user, tauri, 'lokal/life-4');
    await user.click(screen.getByRole('button', { name: 'anhang.pdf entfernen' }));
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Denktiefe
    await startMockJob(user, tauri, 'lokal/life-5');
    await user.selectOptions(screen.getByLabelText(/^Denktiefe \(Stand/i), 'low');
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Max. Ausgabe-Token
    await startMockJob(user, tauri, 'lokal/life-6');
    const maxOutInput = screen.getByLabelText(/Max\. Ausgabe-Token/i);
    await user.clear(maxOutInput);
    await user.type(maxOutInput, '16384');
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Name (optional)
    await startMockJob(user, tauri, 'lokal/life-7');
    await user.type(screen.getByLabelText('Name (optional)'), 'Neuer Lauf');
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Code-Ausführung
    await startMockJob(user, tauri, 'lokal/life-8');
    await user.click(screen.getByRole('checkbox', { name: /Bilder erzeugen lassen/ }));
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Modellwechsel
    await startMockJob(user, tauri, 'lokal/life-9');
    await user.selectOptions(screen.getByLabelText('Modell'), 'gemini-4-neon');
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Betriebsartwechsel
    await startMockJob(user, tauri, 'lokal/life-10');
    await user.selectOptions(screen.getByLabelText('Betriebsart'), 'background');
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());
  });

  it('behält den Hinweis beim Tabwechsel und blendet ihn bei Abschluss oder Entfernen des Jobs aus', async () => {
    const user = userEvent.setup();
    let seq = 0;
    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'start_job') {
          seq += 1;
          return `lokal/term-${seq}`;
        }
        return undefined;
      },
    });
    render(App);

    const startMsg = /Job gestartet\. Der Status wird alle 10 Sekunden/;
    await startMockJob(user, tauri, 'lokal/term-1');

    // Tabwechsel nach „Jobs & Ergebnisse“ und „Live-Chat“ und zurück erhält Hinweis
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(screen.getByRole('button', { name: 'Neue Anfrage' }));
    expect(await screen.findByText(startMsg)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    await user.click(screen.getByRole('button', { name: 'Neue Anfrage' }));
    expect(await screen.findByText(startMsg)).toBeInTheDocument();

    // Fremder abgeschlossener Job darf den Hinweis nicht löschen
    tauri.emitJobEvent({
      kind: 'updated',
      name: 'batches/other',
      previous_name: null,
      status: 'succeeded',
    });
    expect(screen.getByText(startMsg)).toBeInTheDocument();

    // Placeholder -> running hält den Hinweis aktiv, danach terminale Status prüfen
    tauri.emitJobEvent({
      kind: 'updated',
      name: 'batches/term-1',
      previous_name: 'lokal/term-1',
      status: 'running',
    });
    await waitFor(() => expect(screen.getByText(startMsg)).toBeInTheDocument());

    tauri.emitJobEvent({
      kind: 'updated',
      name: 'batches/term-1',
      previous_name: null,
      status: 'succeeded',
    });
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());

    // Verspätetes label_chosen nach Abschluss darf nichts mehr setzen
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'batches/term-1',
      previous_name: null,
      label: 'Nachzügler',
      generated: true,
      warning: null,
    });
    expect(screen.queryByText(/Nachzügler/)).not.toBeInTheDocument();

    // Weitere terminale Status: failed, cancelled, expired
    for (const status of ['failed', 'cancelled', 'expired'] as const) {
      const placeholder = await startMockJob(user, tauri, `lokal/term-${seq + 1}`);
      tauri.emitJobEvent({
        kind: 'updated',
        name: placeholder,
        previous_name: null,
        status,
      });
      await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());
    }

    // removed räumt den Hinweis ebenfalls ab
    const removedPlaceholder = await startMockJob(user, tauri, `lokal/term-${seq + 1}`);
    tauri.emitJobEvent({ kind: 'removed', name: removedPlaceholder });
    await waitFor(() => expect(screen.queryByText(startMsg)).not.toBeInTheDocument());
  });

  it('blendet Start-Fehler bei anschließender Bearbeitung aus', async () => {
    const user = userEvent.setup();
    setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'start_job') throw new Error('Start fehlgeschlagen');
        return undefined;
      },
    });
    render(App);

    const startBtn = await screen.findByRole('button', { name: 'Batch starten' });
    const promptsInput = screen.getByLabelText(/^Prompts$/i);
    await user.type(promptsInput, 'Fehlerhafter Lauf');
    await waitFor(() => expect(startBtn).toBeEnabled());
    await user.click(startBtn);
    expect(await screen.findByText(/Start fehlgeschlagen/)).toBeInTheDocument();

    await user.type(promptsInput, ' korrigiert');
    await waitFor(() => expect(screen.queryByText(/Start fehlgeschlagen/)).not.toBeInTheDocument());
  });

  it('unterscheidet Übernahme-Hinweise mit und ohne fehlende Dateien', async () => {
    const user = userEvent.setup();
    let missingFiles: string[] = [];
    setupTauriMocks({
      jobs: [makeJobEntry({ name: 'batches/reuse-1', label: 'Quelle' })],
      dialogResult: ['/tmp/bericht.pdf'],
      onInvoke(cmd) {
        if (cmd === 'reuse_job_inputs') {
          return makeReusedInputs({
            file_paths: missingFiles.length > 0 ? [] : ['/tmp/vorhanden.pdf'],
            missing_files: missingFiles,
            note:
              missingFiles.length > 0
                ? 'Eingaben übernommen. Bitte die Dateien erneut anhängen: bericht.pdf.'
                : 'Eingaben aus „Quelle“ übernommen.',
          });
        }
        return undefined;
      },
    });
    render(App);

    // Ohne fehlende Dateien: verschwindet bei Prompt-Änderung
    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Eingaben übernehmen' }));
    expect(await screen.findByText('Eingaben aus „Quelle“ übernommen.')).toBeInTheDocument();

    await user.type(screen.getByLabelText(/^Prompts$/i), ' geändert');
    await waitFor(() =>
      expect(screen.queryByText('Eingaben aus „Quelle“ übernommen.')).not.toBeInTheDocument(),
    );

    // Mit fehlenden Dateien: bleibt bei Prompt-/Optionsänderung sichtbar, verschwindet bei Dateiänderung
    missingFiles = ['bericht.pdf'];
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Eingaben übernehmen' }));
    const missingNote = 'Eingaben übernommen. Bitte die Dateien erneut anhängen: bericht.pdf.';
    expect(await screen.findByText(missingNote)).toBeInTheDocument();

    await user.type(screen.getByLabelText(/^Prompts$/i), ' ergänzt');
    await user.selectOptions(screen.getByLabelText(/^Denktiefe \(Stand/i), 'low');
    expect(screen.getByText(missingNote)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    await waitFor(() => expect(screen.queryByText(missingNote)).not.toBeInTheDocument());
  });
});

describe('App – Desktop-Benachrichtigungen (#122)', () => {
  it('sendet genau eine Benachrichtigung beim finished-Event und nicht bei polled/updated', async () => {
    const tauri = setupTauriMocks({
      jobs: [makeJobEntry({ name: 'batches/n-1', label: 'Nachtlauf', status: 'running' })],
    });
    const { sendNotificationMock } = await import('./test/tauriMock');
    render(App);

    await waitFor(() => expect(tauri.listenerCount('job-event')).toBe(1));
    await waitFor(() => expect(tauri.notificationActionListenerCount()).toBe(1));

    tauri.emitJobEvent({
      kind: 'polled',
      name: 'batches/n-1',
      status: 'running',
      provider_state: 'JOB_STATE_RUNNING',
    });
    tauri.emitJobEvent({
      kind: 'updated',
      name: 'batches/n-1',
      previous_name: null,
      status: 'succeeded',
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(sendNotificationMock).not.toHaveBeenCalled();

    tauri.emitJobEvent({
      kind: 'finished',
      name: 'batches/n-1',
      label: 'Nachtlauf',
      provider: 'gemini',
      mode: 'batch',
      status: 'succeeded',
    });
    await waitFor(() => {
      expect(sendNotificationMock).toHaveBeenCalledTimes(1);
    });
    expect(sendNotificationMock).toHaveBeenCalledWith({
      title: 'Batch abgeschlossen',
      body: '„Nachtlauf“ ist fertig.',
      extra: { jobName: 'batches/n-1' },
    });
  });

  it('persistiert Deaktivierung über Remount, unterdrückt Meldungen und unterstützt Test-Button', async () => {
    const user = userEvent.setup();
    const tauri = setupTauriMocks({ jobs: [] });
    const { sendNotificationMock } = await import('./test/tauriMock');
    const first = render(App);

    await user.click(await screen.findByRole('button', { name: 'Import & Einstellungen' }));
    const checkbox = await screen.findByRole('checkbox', {
      name: 'Desktop-Benachrichtigungen bei Job-Abschluss aktivieren',
    });
    expect(checkbox).toBeChecked();

    await user.click(screen.getByRole('button', { name: 'Test-Benachrichtigung senden' }));
    expect(
      await screen.findByText('Test-Benachrichtigung wurde an das System gesendet.'),
    ).toHaveClass('notice', 'ok');
    expect(sendNotificationMock).toHaveBeenCalledTimes(1);
    sendNotificationMock.mockClear();

    await user.click(checkbox);
    expect(checkbox).not.toBeChecked();
    tauri.emitJobEvent({
      kind: 'finished',
      name: 'batches/n-off',
      label: 'Stumm',
      provider: 'gemini',
      mode: 'batch',
      status: 'failed',
    });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(sendNotificationMock).not.toHaveBeenCalled();

    first.unmount();
    const secondTauri = setupTauriMocks({ jobs: [] });
    render(App);
    await waitFor(() => expect(secondTauri.listenerCount('job-event')).toBe(1));
    await user.click(await screen.findByRole('button', { name: 'Import & Einstellungen' }));
    expect(
      await screen.findByRole('checkbox', {
        name: 'Desktop-Benachrichtigungen bei Job-Abschluss aktivieren',
      }),
    ).not.toBeChecked();
  });

  it('fokussiert bei Klick das Hauptfenster und öffnet den zugehörigen Job auch trotz Suchfilter', async () => {
    const user = userEvent.setup();
    const jobs = [
      makeJobEntry({ name: 'batches/a', label: 'Anderer Lauf' }),
      makeJobEntry({ name: 'batches/target', label: 'Ziel-Bericht' }),
    ];
    const tauri = setupTauriMocks({
      onInvoke(cmd, args) {
        if (cmd === 'list_jobs') {
          const q = String(args?.search ?? '').trim().toLowerCase();
          return q ? jobs.filter((j) => j.label.toLowerCase().includes(q)) : jobs;
        }
        return undefined;
      },
    });
    render(App);

    await waitFor(() => expect(tauri.notificationActionListenerCount()).toBe(1));

    // Suchfilter setzen, der den Ziel-Job ausschließt
    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    const search = screen.getByPlaceholderText(/Suchen/i);
    await user.type(search, 'Anderer');
    await waitFor(() => {
      expect(screen.getByRole('heading', { name: 'Anderer Lauf' })).toBeInTheDocument();
    });

    // Klick auf Job-Benachrichtigung wechselt zu Tab & Job und hebt Suchfilter auf
    await user.click(screen.getByRole('button', { name: 'Import & Einstellungen' }));
    tauri.emitNotificationAction({
      actionId: 'tap',
      notification: { extra: { jobName: 'batches/target' } },
    });

    await waitFor(() => {
      expect(tauri.calls.some((c) => c.cmd === 'focus_main_window')).toBe(true);
      expect(screen.getByRole('heading', { name: 'Ziel-Bericht' })).toBeInTheDocument();
    });

    // Klick ohne jobName fokussiert nur das Fenster, ohne Tab zu wechseln
    tauri.calls.length = 0;
    await user.click(screen.getByRole('button', { name: 'Import & Einstellungen' }));
    tauri.emitNotificationAction({ actionId: 'tap', notification: {} });
    await waitFor(() => {
      expect(tauri.calls.some((c) => c.cmd === 'focus_main_window')).toBe(true);
    });
    expect(screen.getByTestId('notification-settings-card')).toBeInTheDocument();
  });

  it('zeigt links oben im Tauri-Modus die Version aus app_info und in der Browser-Vorschau APP_VERSION', async () => {
    setupTauriMocks({
      appInfo: { ...defaultAppInfo(), version: '0.4.0' },
    });
    const tauriView = render(App);

    await waitFor(() => {
      expect(screen.getByTestId('app-brand-subtitle')).toHaveTextContent(
        'Ubuntu 26.04 · Wayland · v0.4.0',
      );
    });
    expect(screen.queryByText(/M4/)).not.toBeInTheDocument();
    tauriView.unmount();

    setupTauriMocks({ tauriRuntime: false });
    render(App);

    await waitFor(() => {
      expect(screen.getByTestId('app-brand-subtitle')).toHaveTextContent(
        `Ubuntu 26.04 · Wayland · v${APP_VERSION}`,
      );
    });
  });

  it('setzt den Gemini-Prompt-Cache-Standard modusabhängig (Live-Chat an, Hintergrund aus)', async () => {
    const user = userEvent.setup();
    setupTauriMocks({ keyStatuses: defaultKeyStatuses({ gemini: true }) });
    render(App);

    // Im Batch-Modus ist die Prompt-Cache-Checkbox ausgeblendet
    await screen.findByRole('button', { name: 'Batch starten' });
    expect(screen.queryByRole('checkbox', { name: /Prompt-Cache/ })).not.toBeInTheDocument();

    // Wechsel in den Live-Chat -> standardmäßig aktiviert
    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    await user.click(screen.getByText('Dateien, Systemanweisung & Optionen').closest('summary')!);
    expect(
      await screen.findByRole('checkbox', { name: /Implizites Prompt-Caching nutzen/ }),
    ).toBeChecked();

    // Zurück in „Neue Anfrage“ -> Hintergrund-Modus -> standardmäßig deaktiviert
    await user.click(screen.getByRole('button', { name: 'Neue Anfrage' }));
    await user.selectOptions(screen.getByLabelText('Betriebsart'), 'background');
    expect(
      await screen.findByRole('checkbox', { name: /Implizites Prompt-Caching nutzen/ }),
    ).not.toBeChecked();
  });
});

describe('App – Hinweistext-Lebenszyklus im Tab „Live-Chat“ (#117)', () => {
  function makeCompletedRow(key: string, prompt: string, text: string, finish = 'STOP') {
    return {
      key,
      prompt,
      text,
      thinking: null,
      model: 'gemini-4-carbon',
      finish,
      finish_notice: null,
      usage: { input: 10, cached: 0, thinking: 0, output: 5, tool: 0 },
      error: null,
      secs: 1,
      files: [],
    };
  }

  async function startLiveChatWithLabelNotice(
    user: ReturnType<typeof userEvent.setup>,
    tauri: ReturnType<typeof setupTauriMocks>,
    sessionId: string,
    label: string,
    warning: string | null = null,
  ) {
    const draftInput = screen.getByPlaceholderText(/Nachricht schreiben/);
    await user.type(draftInput, 'Erste Frage');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => expect(tauri.listenerCount('job-event')).toBe(1));
    await waitFor(() => expect(tauri.listenerCount('live-chat-event')).toBe(1));

    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: sessionId,
      row_key: 'prompt-1',
      row: makeCompletedRow('prompt-1', 'Erste Frage', 'Erste Antwort'),
    });
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: sessionId,
      previous_name: null,
      label,
      generated: warning === null,
      warning,
    });
    const expectedText = warning
      ? `${warning} Der Chat heißt „${label}“.`
      : `Chat-Name aus dem ersten Prompt erzeugt: „${label}“.`;
    expect(await screen.findByText(expectedText)).toBeInTheDocument();
    return expectedText;
  }

  it('erhält liveChatLabelNotice nach completed/Tabwechsel und blendet es bei Entwurf, Optionen, Folgerunde, Retry und Anbieterwechsel aus', async () => {
    const user = userEvent.setup();
    let seq = 0;
    let activeSession = '';
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true, claude: true }),
      dialogResult: ['/tmp/chat.pdf'],
      onInvoke(cmd, args) {
        if (cmd === 'send_live_chat_message') {
          const req = args?.request as { session_id: string | null };
          if (!req.session_id) {
            seq += 1;
            activeSession = `live/lbl-${seq}`;
          }
          return { session_id: activeSession, row_key: req.session_id ? 'prompt-2' : 'prompt-1' };
        }
        if (cmd === 'retry_live_chat_turn') {
          return { session_id: activeSession, row_key: 'prompt-1' };
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Live-Chat' }));
    await user.click(screen.getByText('Dateien, Systemanweisung & Optionen').closest('summary')!);

    // 1. Bleibt nach completed und bloßen Tabwechseln sichtbar, verschwindet beim Tippen
    let noticeText = await startLiveChatWithLabelNotice(user, tauri, 'live/lbl-1', 'Titel 1');
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    expect(await screen.findByText(noticeText)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Neue Anfrage' }));
    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    expect(await screen.findByText(noticeText)).toBeInTheDocument();

    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Z');
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    // 2. Folgerunde in derselben Sitzung (sessionId vorhanden) blendet Label-Warnung aus
    await user.click(screen.getByRole('button', { name: 'Neuer Chat' }));
    await user.click(screen.getByRole('button', { name: 'Verwerfen & neu' }));
    noticeText = await startLiveChatWithLabelNotice(
      user,
      tauri,
      'live/lbl-2',
      'Fallback 2',
      'Quota knapp.',
    );
    await user.click(screen.getByRole('button', { name: 'Antwort neu generieren' }));
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());
    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: 'live/lbl-2',
      row_key: 'prompt-1',
      row: makeCompletedRow('prompt-1', 'Erste Frage', 'Retry-Antwort'),
    });
    expect(await screen.findByText('Retry-Antwort')).toBeInTheDocument();

    // 3. Options-, Anhangs-, Modell-, Namens-, Seitenleisten- und Anbieteränderung
    const startFresh = async (label: string) => {
      await user.click(screen.getByRole('button', { name: 'Neuer Chat' }));
      return startLiveChatWithLabelNotice(
        user,
        tauri,
        `live/lbl-${seq + 1}`,
        label,
      );
    };

    noticeText = await startFresh('Titel 3');
    await user.type(screen.getByLabelText('Systemanweisung (optional)'), 'Knapp');
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    noticeText = await startFresh('Titel 4');
    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    noticeText = await startFresh('Titel 5');
    await user.selectOptions(screen.getByLabelText(/^Denktiefe \(Stand/i), 'low');
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    noticeText = await startFresh('Titel 6');
    const maxOut = screen.getByLabelText(/Max\. Ausgabe-Token/i);
    await user.clear(maxOut);
    await user.type(maxOut, '8192');
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    noticeText = await startFresh('Titel 7');
    await user.type(screen.getByLabelText('Chat-Name (optional)'), 'Manuell');
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    noticeText = await startFresh('Titel 8');
    await user.click(screen.getByRole('checkbox', { name: /Bilder erzeugen lassen/ }));
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    noticeText = await startFresh('Titel 9');
    await user.selectOptions(screen.getByLabelText('Modell'), 'gemini-4-neon');
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());

    noticeText = await startFresh('Titel 10');
    const namingSummary = screen.getByText('Namen der Einträge').closest('summary')!;
    await user.click(namingSummary);
    await user.click(screen.getByRole('checkbox', { name: 'Name aus dem Prompt erzeugen' }));
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());
    await user.click(screen.getByRole('checkbox', { name: 'Name aus dem Prompt erzeugen' }));

    noticeText = await startFresh('Titel 11');
    await user.click(screen.getByRole('button', { name: 'Claude' }));
    await waitFor(() => expect(screen.queryByText(noticeText)).not.toBeInTheDocument());
  });

  it('blendet liveChatLabelNotice auch beim Senden einer zweiten Runde sofort aus', async () => {
    const user = userEvent.setup();
    let round = 0;
    const tauri = setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true }),
      onInvoke(cmd) {
        if (cmd === 'send_live_chat_message') {
          round += 1;
          return { session_id: 'live/r2-session', row_key: `prompt-${round}` };
        }
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Live-Chat' }));
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Runde 1');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => expect(tauri.listenerCount('job-event')).toBe(1));

    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: 'live/r2-session',
      row_key: 'prompt-1',
      row: makeCompletedRow('prompt-1', 'Runde 1', 'Antwort 1'),
    });
    expect(await screen.findByText('Antwort 1')).toBeInTheDocument();
    // Tippen vor label_chosen beendet das Tracking für liveChatLabelNotice
    const draft = screen.getByPlaceholderText(/Nachricht schreiben/);
    await waitFor(() => expect(draft).toBeEnabled());
    await user.type(draft, 'Runde 2');
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'live/r2-session',
      previous_name: null,
      label: 'Später Name',
      generated: true,
      warning: null,
    });
    expect(
      screen.queryByText('Chat-Name aus dem ersten Prompt erzeugt: „Später Name“.'),
    ).not.toBeInTheDocument();
    // Header-Titel der selben Sitzung darf weiterhin synchronisiert werden
    expect(await screen.findByText('Später Name')).toBeInTheDocument();

    // Senden von Runde 2 lässt keinen veralteten Label-Hinweis erscheinen
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => expect(tauri.calls.filter((c) => c.cmd === 'send_live_chat_message')).toHaveLength(2));
    expect(
      screen.queryByText('Chat-Name aus dem ersten Prompt erzeugt: „Später Name“.'),
    ).not.toBeInTheDocument();
  });

  it('ignoriert verspätete label_chosen-Events eines verlassenen, neuen oder anderen Chats', async () => {
    const user = userEvent.setup();
    let seq = 0;
    let resolveSecond!: (val: { session_id: string; row_key: string }) => void;
    const otherLive = makeJobEntry({
      name: 'live/other-chat',
      mode: 'live_chat',
      label: 'Anderer Chat',
      rows: [makeCompletedRow('prompt-1', 'Alt', 'Alt-Antwort')],
    });
    const tauri = setupTauriMocks({
      jobs: [otherLive],
      onInvoke(cmd, args) {
        if (cmd === 'send_live_chat_message') {
          seq += 1;
          if (seq === 2) {
            return new Promise((resolve) => {
              resolveSecond = resolve;
            });
          }
          return { session_id: `live/gone-${seq}`, row_key: 'prompt-1' };
        }
        if (cmd === 'get_job' && args?.name === 'live/other-chat') return otherLive;
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Live-Chat' }));
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Chat 1');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => expect(tauri.listenerCount('job-event')).toBe(1));
    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: 'live/gone-1',
      row_key: 'prompt-1',
      row: makeCompletedRow('prompt-1', 'Chat 1', 'Antwort 1'),
    });

    // Verlassen über „Neuer Chat“: verspätetes label_chosen darf weder Titel noch Hinweis setzen
    await user.click(screen.getByRole('button', { name: 'Neuer Chat' }));
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'live/gone-1',
      previous_name: null,
      label: 'Geistertitel',
      generated: true,
      warning: null,
    });
    expect(screen.queryByText(/Geistertitel/)).not.toBeInTheDocument();

    // Neuer Chat während awaitingLiveStart: fremdes gepuffertes label_chosen wird verworfen
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Chat 2');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'live/gone-1',
      previous_name: null,
      label: 'Alter Puffer',
      generated: true,
      warning: null,
    });
    resolveSecond({ session_id: 'live/gone-2', row_key: 'prompt-1' });
    await waitFor(() =>
      expect(tauri.calls.filter((c) => c.cmd === 'send_live_chat_message')).toHaveLength(2),
    );
    expect(screen.queryByText(/Alter Puffer/)).not.toBeInTheDocument();

    // Nach Wechsel zu anderem gespeicherten Chat: verspätetes label_chosen von live/gone-2 ignorieren
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Im Live-Chat öffnen' }));
    expect(await screen.findByText('Alt-Antwort')).toBeInTheDocument();

    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'live/gone-2',
      previous_name: null,
      label: 'Fremder Nachzügler',
      generated: true,
      warning: null,
    });
    expect(screen.queryByText(/Fremder Nachzügler/)).not.toBeInTheDocument();
    expect(screen.getByText('Anderer Chat')).toBeInTheDocument();
  });

  it('unterscheidet Seed-Hinweise mit und ohne missing_files', async () => {
    const user = userEvent.setup();
    let missingFiles: string[] = [];
    setupTauriMocks({
      keyStatuses: defaultKeyStatuses({ gemini: true, claude: true }),
      jobs: [makeJobEntry({ name: 'batches/seed-src', label: 'Seed Quelle' })],
      dialogResult: ['/tmp/neu.pdf'],
      onInvoke(cmd) {
        if (cmd === 'prepare_live_chat_from_row') {
          return {
            provider: 'gemini',
            model: 'gemini-4-carbon',
            label: 'Chat: Seed Quelle',
            system: '',
            think: 'high',
            max_out: 32768,
            file_paths: [],
            missing_files: missingFiles,
            turns: [{ prompt: 'P', text: 'A', thinking: null, model: 'gemini-4-carbon' }],
            note:
              missingFiles.length > 0
                ? 'Live-Chat vorbereitet. Bitte fehlende Dateien bei Bedarf erneut anhängen: bericht.pdf.'
                : 'Live-Chat aus „Seed Quelle“ vorbereitet (1 Runde(n)).',
          };
        }
        if (cmd === 'send_live_chat_message') {
          return { session_id: 'live/from-seed', row_key: 'prompt-2' };
        }
        return undefined;
      },
    });
    render(App);

    // Ohne missing_files: bleibt bei Tabwechsel, verschwindet beim Tippen
    await user.click(await screen.findByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Live-Chat starten' }));
    const plainSeedNote = 'Live-Chat aus „Seed Quelle“ vorbereitet (1 Runde(n)).';
    expect(await screen.findByText(plainSeedNote)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(screen.getByRole('button', { name: 'Live-Chat' }));
    expect(await screen.findByText(plainSeedNote)).toBeInTheDocument();
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Weiter');
    await waitFor(() => expect(screen.queryByText(plainSeedNote)).not.toBeInTheDocument());

    // Mit missing_files: bleibt bei Tippen & Options-/Modelländerung, verschwindet bei Dateiänderung
    missingFiles = ['bericht.pdf'];
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Live-Chat starten' }));
    const missingSeedNote =
      'Live-Chat vorbereitet. Bitte fehlende Dateien bei Bedarf erneut anhängen: bericht.pdf.';
    expect(await screen.findByText(missingSeedNote)).toBeInTheDocument();

    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Noch eine Frage');
    await user.click(screen.getByText('Dateien, Systemanweisung & Optionen').closest('summary')!);
    await user.selectOptions(screen.getByLabelText(/^Denktiefe \(Stand/i), 'low');
    await user.selectOptions(screen.getByLabelText('Modell'), 'gemini-4-neon');
    expect(screen.getByText(missingSeedNote)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    await waitFor(() => expect(screen.queryByText(missingSeedNote)).not.toBeInTheDocument());

    // Mit missing_files: verschwindet auch beim Versand
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Live-Chat starten' }));
    expect(await screen.findByText(missingSeedNote)).toBeInTheDocument();
    await user.type(screen.getByPlaceholderText(/Nachricht schreiben/), 'Trotzdem senden');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => expect(screen.queryByText(missingSeedNote)).not.toBeInTheDocument());

    // Mit missing_files: verschwindet auch beim Anbieterwechsel
    await user.click(screen.getByRole('button', { name: 'Jobs & Ergebnisse' }));
    await user.click(await screen.findByRole('button', { name: 'Live-Chat starten' }));
    expect(await screen.findByText(missingSeedNote)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Claude' }));
    await waitFor(() => expect(screen.queryByText(missingSeedNote)).not.toBeInTheDocument());
  });

  it('verwaltet snapshot.notice bei Export, Send-/Retry-Fehler, cancelled, PAUSE_TURN und Auto-Label-Sync', async () => {
    const user = userEvent.setup();
    let failSend = true;
    let failRetry = true;
    const saved = makeJobEntry({
      name: 'live/notices',
      mode: 'live_chat',
      label: '',
      file_stem: 'notices',
      rows: [makeCompletedRow('prompt-1', 'Frage', 'Antwort')],
    });
    const tauri = setupTauriMocks({
      jobs: [saved],
      saveDialogResult: '/tmp/export/live.md',
      onInvoke(cmd) {
        if (cmd === 'send_live_chat_message') {
          if (failSend) throw new Error('Senden fehlgeschlagen');
          return { session_id: 'live/notices', row_key: 'prompt-1' };
        }
        if (cmd === 'retry_live_chat_turn') {
          if (failRetry) throw new Error('Retry fehlgeschlagen');
          return { session_id: 'live/notices', row_key: 'prompt-1' };
        }
        if (cmd === 'export_job_markdown') return 42;
        return undefined;
      },
    });
    render(App);

    await user.click(await screen.findByRole('button', { name: 'Live-Chat' }));
    const draft = screen.getByPlaceholderText(/Nachricht schreiben/);

    // Send-Fehler bleibt nach Entwurfs-Wiederherstellung sichtbar und verschwindet bei Bearbeitung
    await user.type(draft, 'Testnachricht');
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    expect(await screen.findByText(/Senden fehlgeschlagen/)).toBeInTheDocument();
    expect(draft).toHaveValue('Testnachricht');
    await user.type(draft, '!');
    await waitFor(() => expect(screen.queryByText(/Senden fehlgeschlagen/)).not.toBeInTheDocument());

    // Erfolgreiches Senden -> cancelled -> label_chosen synchronisiert jobLabel ohne Abbruch-Banner zu löschen
    failSend = false;
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    await waitFor(() => expect(tauri.listenerCount('live-chat-event')).toBe(1));
    tauri.emitLiveChatEvent({
      kind: 'cancelled',
      session_id: 'live/notices',
      row_key: 'prompt-1',
      row: makeCompletedRow('prompt-1', 'Testnachricht!', 'Teil', 'CANCELLED'),
    });
    const cancelledBanner = /Antwort abgebrochen – bisheriger Stand wurde gespeichert/;
    expect(await screen.findByText(cancelledBanner)).toBeInTheDocument();

    tauri.emitJobEvent({
      kind: 'label_chosen',
      name: 'live/notices',
      previous_name: null,
      label: 'Auto-Titel nach Abbruch',
      generated: true,
      warning: null,
    });
    const labelBanner = 'Chat-Name aus dem ersten Prompt erzeugt: „Auto-Titel nach Abbruch“.';
    expect(await screen.findByText(labelBanner)).toBeInTheDocument();
    expect(screen.getByText(cancelledBanner)).toBeInTheDocument();

    // Tippen blendet beide Banner aus, Rundenhinweis bleibt stehen
    await user.type(draft, 'Weiter');
    await waitFor(() => {
      expect(screen.queryByText(cancelledBanner)).not.toBeInTheDocument();
      expect(screen.queryByText(labelBanner)).not.toBeInTheDocument();
    });
    expect(screen.getByText(/Die Antwort wurde abgebrochen/)).toBeInTheDocument();

    // Markdown-Export-Hinweis verschwindet beim Bearbeiten
    await user.click(screen.getByRole('button', { name: 'Als Markdown exportieren' }));
    expect(await screen.findByText('Markdown exportiert: live.md')).toBeInTheDocument();
    await user.type(draft, 'x');
    await waitFor(() =>
      expect(screen.queryByText('Markdown exportiert: live.md')).not.toBeInTheDocument(),
    );

    // Retry-Fehler verschwindet beim Bearbeiten
    await user.click(screen.getByRole('button', { name: 'Antwort neu generieren' }));
    expect(await screen.findByText(/Retry fehlgeschlagen/)).toBeInTheDocument();
    await user.type(draft, 'y');
    await waitFor(() => expect(screen.queryByText(/Retry fehlgeschlagen/)).not.toBeInTheDocument());

    // PAUSE_TURN und failed-Event-Hinweise verschwinden beim Tippen
    failRetry = false;
    await user.click(screen.getByRole('button', { name: 'Antwort neu generieren' }));
    await waitFor(() => expect(tauri.calls.filter((c) => c.cmd === 'retry_live_chat_turn')).toHaveLength(2));
    tauri.emitLiveChatEvent({
      kind: 'completed',
      session_id: 'live/notices',
      row_key: 'prompt-1',
      row: makeCompletedRow('prompt-1', 'Testnachricht!', 'Pausiert', 'PAUSE_TURN'),
    });
    const pauseBanner = /der Sandbox-Container bleibt erhalten\. Du kannst einfach weiterschreiben\./;
    expect(await screen.findByText(pauseBanner)).toBeInTheDocument();
    await user.type(draft, 'z');
    await waitFor(() => expect(screen.queryByText(pauseBanner)).not.toBeInTheDocument());
    expect(screen.getByText(/längere Werkzeug-Ausführung/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Antwort neu generieren' }));
    await waitFor(() => expect(tauri.calls.filter((c) => c.cmd === 'retry_live_chat_turn')).toHaveLength(3));
    tauri.emitLiveChatEvent({
      kind: 'failed',
      session_id: 'live/notices',
      row_key: 'prompt-1',
      row: { ...makeCompletedRow('prompt-1', 'Testnachricht!', '', 'FAILED'), error: 'Boom' },
      message: 'Streamfehler',
    });
    expect(
      await screen.findByText('Streamfehler', { selector: '.live-chat-card > .notice.err' }),
    ).toBeInTheDocument();
    await user.type(draft, '!');
    await waitFor(() =>
      expect(
        screen.queryByText('Streamfehler', { selector: '.live-chat-card > .notice.err' }),
      ).not.toBeInTheDocument(),
    );
    expect(screen.getByText('Streamfehler', { selector: '.chat-turn .notice.err' })).toBeInTheDocument();
  });
});
