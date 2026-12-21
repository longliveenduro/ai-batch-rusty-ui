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
        : { name: 'gemini-4-carbon', best: true, custom: false, efforts: ['low', 'medium', 'high'] },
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
    expect(screen.queryByText(/Prompt-Cache halten/)).not.toBeInTheDocument();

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
    expect(screen.getByText('Job läuft.')).toHaveClass('notice', 'ok');

    await rerender(makeProps({ starting: true }));
    expect(screen.getByRole('button', { name: 'Startet …' })).toBeDisabled();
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
