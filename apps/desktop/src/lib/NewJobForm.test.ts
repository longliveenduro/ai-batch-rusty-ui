import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import NewJobForm from './NewJobForm.svelte';
import { defaultProviders } from '../test/tauriMock';
import type { ExecutionMode, KeyStatus, ModelItem, ProviderId, ProviderSpec } from './api';
import type { StatusMessage } from './jobState';

type FormOverrides = {
  selectedProvider?: ProviderId;
  currentProvider?: ProviderSpec | null;
  currentModel?: ModelItem | null;
  currentKeyStatus?: KeyStatus | null;
  selectedMode?: ExecutionMode;
  selectedFiles?: string[];
  fileProblems?: string[];
  effortsAsOf?: string;
  autoName?: boolean;
  geminiKeyConfigured?: boolean;
  nameSourceChars?: number;
  starting?: boolean;
  lastSubmittedProgress?: string | undefined;
  submitStatus?: StatusMessage | null;
  jobLabel?: string;
  systemPrompt?: string;
  promptsText?: string;
  selectedEffort?: string;
  maxOutputTokens?: number;
  enablePromptCache?: boolean;
  enableCodeExecution?: boolean;
  onFilesChange?: (next: string[]) => void;
  onStartJob?: () => void;
};

function makeProps(overrides: FormOverrides = {}) {
  const selectedProvider = overrides.selectedProvider ?? 'gemini';
  const providers = defaultProviders();
  const provider =
    overrides.currentProvider !== undefined
      ? overrides.currentProvider
      : (providers.find((p) => p.provider === selectedProvider) ?? null);
  return {
    selectedProvider,
    currentProvider: provider,
    currentModel:
      overrides.currentModel !== undefined
        ? overrides.currentModel
        : {
            name: 'gemini-4-carbon',
            best: true,
            custom: false,
            efforts: ['low', 'medium', 'high'],
            default_effort: 'high',
          },
    currentKeyStatus:
      overrides.currentKeyStatus !== undefined
        ? overrides.currentKeyStatus
        : {
            provider: selectedProvider,
            display_name: provider?.display_name ?? selectedProvider,
            env_var_name: provider?.env_var_name ?? 'API_KEY',
            configured: true,
            source: 'keyring' as const,
          },
    selectedMode: overrides.selectedMode ?? 'batch',
    selectedFiles: overrides.selectedFiles ?? [],
    fileProblems: overrides.fileProblems ?? [],
    effortsAsOf: overrides.effortsAsOf ?? '18.12.2026',
    autoName: overrides.autoName ?? true,
    geminiKeyConfigured: overrides.geminiKeyConfigured ?? true,
    nameSourceChars: overrides.nameSourceChars ?? 1500,
    starting: overrides.starting ?? false,
    lastSubmittedProgress: overrides.lastSubmittedProgress,
    submitStatus: overrides.submitStatus ?? null,
    jobLabel: overrides.jobLabel ?? '',
    systemPrompt: overrides.systemPrompt ?? 'Systemregel',
    promptsText: overrides.promptsText ?? 'Erster Prompt\n---\nZweiter Prompt',
    selectedEffort: overrides.selectedEffort ?? 'Standard',
    maxOutputTokens: overrides.maxOutputTokens ?? 32768,
    enablePromptCache: overrides.enablePromptCache ?? false,
    enableCodeExecution: overrides.enableCodeExecution ?? false,
    onFilesChange: overrides.onFilesChange ?? vi.fn(),
    onStartJob: overrides.onStartJob ?? vi.fn(),
  };
}

describe('NewJobForm', () => {
  it('zählt Prompts, bietet eigene Denktiefe an und startet den Job', async () => {
    const user = userEvent.setup();
    const onStartJob = vi.fn();

    render(NewJobForm, makeProps({ selectedEffort: 'ultra', onStartJob }));

    expect(screen.getByText(/2 erkannt/)).toBeInTheDocument();
    const effortSelect = screen.getByLabelText('Denktiefe (Stand 18.12.2026)');
    expect(within(effortSelect).getByRole('option', { name: 'ultra' })).toBeInTheDocument();
    expect(effortSelect).toHaveValue('ultra');

    expect(
      screen.getByText('Bilder erzeugen lassen (Code-Ausführung / Matplotlib)'),
    ).toBeInTheDocument();
    expect(screen.queryByRole('checkbox', { name: /Prompt-Cache/ })).not.toBeInTheDocument();

    const startBtn = screen.getByRole('button', { name: 'Batch starten' });
    expect(startBtn).toBeEnabled();
    await user.click(startBtn);
    expect(onStartJob).toHaveBeenCalledTimes(1);
  });

  it('sperrt Start ohne Prompts oder bei Dateiproblemen und zeigt Start-Status', async () => {
    const { rerender } = render(
      NewJobForm,
      makeProps({
        promptsText: '  \n---\n  ',
        selectedMode: 'background',
        lastSubmittedProgress: 'Upload 1/2',
        submitStatus: { kind: 'ok', text: 'Job läuft.' },
      }),
    );

    expect(screen.getByText(/0 erkannt/)).toBeInTheDocument();
    expect(screen.getByText(/Limit: 1048576/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Im Hintergrund starten' })).toBeDisabled();
    expect(screen.getByText('Upload 1/2')).toBeInTheDocument();
    expect(
      screen.queryByText('Trage mindestens einen Prompt ein, um zu starten.'),
    ).not.toBeInTheDocument();
    expect(screen.getByText('Job läuft.')).toHaveClass('notice', 'ok');

    await rerender(makeProps({ starting: true }));
    expect(screen.getByRole('button', { name: 'Startet …' })).toBeDisabled();
    expect(
      screen.queryByText('Trage mindestens einen Prompt ein, um zu starten.'),
    ).not.toBeInTheDocument();
  });

  it('klappt Systemanweisung leer ein, öffnet sie automatisch bei Inhalt und behält sie nach Leeren offen', async () => {
    const user = userEvent.setup();
    const { rerender } = render(NewJobForm, makeProps({ systemPrompt: '', promptsText: '' }));

    const systemInput = screen.getByLabelText('Systemanweisung (optional)');
    const systemDetails = systemInput.closest('details')!;
    const systemSummary = systemDetails.querySelector('summary')!;
    const promptsInput = screen.getByLabelText(/^Prompts$/i);
    expect(systemDetails.open).toBe(false);
    expect(within(systemSummary).getByText('Optional · bei Bedarf aufklappen')).toBeInTheDocument();
    expect(systemInput).toHaveValue('');
    expect(systemInput).toHaveAttribute('placeholder', expect.stringContaining('Optional'));
    expect(promptsInput).toHaveValue('');
    expect(promptsInput).toHaveAttribute('placeholder', expect.stringContaining('Prompt eingeben'));
    expect(screen.getByRole('button', { name: 'Batch starten' })).toBeDisabled();
    expect(screen.getByText('Trage mindestens einen Prompt ein, um zu starten.')).toBeInTheDocument();

    // Externe Befüllung (z. B. Eingaben übernehmen) klappt automatisch auf und zeigt „Aktiv“
    await rerender(makeProps({ systemPrompt: 'Antworte kurz.', promptsText: '' }));
    expect(systemDetails.open).toBe(true);
    expect(within(systemSummary).getByText('Aktiv')).toHaveClass('badge', 'accent');

    // Leeren darf eine offene Systemanweisung nicht unerwartet zuklappen
    await user.clear(systemInput);
    expect(systemDetails.open).toBe(true);
    expect(within(systemSummary).getByText('Optional · bei Bedarf aufklappen')).toBeInTheDocument();

    await rerender(
      makeProps({
        systemPrompt: '',
        promptsText: '',
        fileProblems: ['„bad.zip“: Dateityp nicht unterstützt.'],
      }),
    );
    expect(screen.getByRole('button', { name: 'Batch starten' })).toBeDisabled();
    expect(
      screen.queryByText('Trage mindestens einen Prompt ein, um zu starten.'),
    ).not.toBeInTheDocument();

    await rerender(
      makeProps({
        systemPrompt: '',
        promptsText: '',
        currentKeyStatus: {
          provider: 'gemini',
          display_name: 'Gemini',
          env_var_name: 'GEMINI_API_KEY',
          configured: false,
          source: null,
        },
      }),
    );
    expect(
      screen.queryByText('Trage mindestens einen Prompt ein, um zu starten.'),
    ).not.toBeInTheDocument();
  });

  it('lässt eine leere Systemanweisung per Klick aufklappen', async () => {
    const user = userEvent.setup();
    render(NewJobForm, makeProps({ systemPrompt: '', promptsText: '' }));

    const systemInput = screen.getByLabelText('Systemanweisung (optional)');
    const systemDetails = systemInput.closest('details')!;
    const systemSummary = systemDetails.querySelector('summary')!;
    expect(systemDetails.open).toBe(false);

    await user.click(systemSummary);
    expect(systemDetails.open).toBe(true);
    await user.type(systemInput, 'Präzise antworten');
    expect(within(systemSummary).getByText('Aktiv')).toHaveClass('badge', 'accent');
  });

  it('sperrt Start bei unvollständiger Gesprächsfortsetzung und gibt nach Eingabe wieder frei', async () => {
    const user = userEvent.setup();
    const unfinishedPrompt = [
      'Einleitung',
      '',
      '[Bisheriger Gesprächsverlauf]',
      '',
      '[Runde 1: Mein Prompt]',
      'Erste Frage',
      '',
      '[Runde 1: Deine Antwort dazu]',
      'Erste Antwort',
      '',
      '[Ende des bisherigen Gesprächsverlaufs]',
      '',
      '[Mein neuer Prompt]',
      '',
    ].join('\n');

    render(NewJobForm, makeProps({ promptsText: unfinishedPrompt }));

    const startBtn = screen.getByRole('button', { name: 'Batch starten' });
    expect(startBtn).toBeDisabled();
    expect(
      screen.getByText(/Unter „\[Mein neuer Prompt\]“ fehlt noch dein neuer Prompt \(Prompt 1\)\./),
    ).toHaveClass('notice', 'warn');

    const promptsInput = screen.getByLabelText(/^Prompts$/i);
    await user.type(promptsInput, 'Weiterführende Frage');
    expect(startBtn).toBeEnabled();
    expect(screen.queryByText(/fehlt noch dein neuer Prompt/)).not.toBeInTheDocument();
  });

  it('zeigt Claude-Cache-Checkbox, Cross-Provider-Hinweis und unreadyHint', async () => {
    const readyClaude: ProviderSpec = {
      ...defaultProviders().find((p) => p.provider === 'claude')!,
      batch_ready: true,
    };

    const { rerender } = render(
      NewJobForm,
      makeProps({
        selectedProvider: 'claude',
        currentProvider: readyClaude,
        jobLabel: '',
        autoName: true,
        geminiKeyConfigured: true,
      }),
    );

    expect(
      screen.getByText('Dateien im Prompt-Cache halten (1 Stunde, Schreiben 2× Eingabepreis)'),
    ).toBeInTheDocument();
    expect(
      screen.getByText(/höchstens 1500\s+Zeichen, ohne Dateien.*Claude-Lauf/),
    ).toBeInTheDocument();

    const claudeCodeCheckbox = screen.getByRole('checkbox', { name: /Dateien erzeugen lassen/ });
    expect(claudeCodeCheckbox.closest('label')).toHaveAttribute(
      'title',
      expect.stringContaining('$OUTPUT_DIR'),
    );
    expect(screen.queryByText(/oberster Ebene in \$OUTPUT_DIR/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Kostenhinweis \(Container-Upload\)/)).not.toBeInTheDocument();

    await userEvent.setup().click(claudeCodeCheckbox);
    expect(screen.getByText(/oberster Ebene in \$OUTPUT_DIR/)).toBeInTheDocument();
    expect(screen.getByText(/Kostenhinweis \(Container-Upload\)/)).toBeInTheDocument();
    expect(screen.getByText(/Sandbox-Analysedateien/)).toBeInTheDocument();

    await rerender(
      makeProps({
        selectedProvider: 'claude',
        currentProvider: readyClaude,
        selectedFiles: ['/tmp/umsatz.xlsx'],
        enableCodeExecution: true,
      }),
    );
    expect(screen.getByText(/1 Analysedatei\(en\) für Sandbox-Upload erkannt:/)).toBeInTheDocument();

    // Gemini Hintergrund: eigene Prompt-Cache-Checkbox samt Hinweis sichtbar
    await rerender(
      makeProps({
        selectedProvider: 'gemini',
        selectedMode: 'background',
      }),
    );
    expect(
      screen.getByRole('checkbox', { name: /Implizites Prompt-Caching nutzen/ }),
    ).toBeInTheDocument();
    expect(screen.getByText(/ab 4\.096 Token/)).toBeInTheDocument();

    await rerender(
      makeProps({
        selectedProvider: 'gemini',
        selectedFiles: ['/tmp/umsatz.xlsx'],
        enableCodeExecution: true,
      }),
    );
    expect(screen.queryByText(/oberster Ebene in \$OUTPUT_DIR/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Kostenhinweis \(Container-Upload\)/)).not.toBeInTheDocument();
    expect(
      screen.getByRole('checkbox', { name: /Bilder erzeugen lassen/ }).closest('label'),
    ).not.toHaveAttribute('title');

    await rerender(
      makeProps({
        selectedProvider: 'openai',
        currentProvider: defaultProviders().find((p) => p.provider === 'openai')!,
        currentKeyStatus: {
          provider: 'openai',
          display_name: 'OpenAI',
          env_var_name: 'OPENAI_API_KEY',
          configured: false,
          source: null,
        },
      }),
    );
    expect(screen.getByText(/Issue #4/)).toBeInTheDocument();
    expect(screen.queryByText(/OPENAI_API_KEY/)).not.toBeInTheDocument();

    await rerender(
      makeProps({
        selectedProvider: 'gemini',
        currentKeyStatus: {
          provider: 'gemini',
          display_name: 'Gemini',
          env_var_name: 'GEMINI_API_KEY',
          configured: false,
          source: null,
        },
      }),
    );
    expect(screen.getByText(/Für Gemini ist kein API-Key hinterlegt\./)).toBeInTheDocument();
    expect(screen.getByText('GEMINI_API_KEY')).toBeInTheDocument();
  });
});
