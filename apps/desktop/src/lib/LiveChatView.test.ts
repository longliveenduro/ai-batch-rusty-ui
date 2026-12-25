import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultKeyStatuses, defaultModels, defaultProviders } from '../test/tauriMock';
import LiveChatView from './LiveChatView.svelte';
import { emptyLiveChatSnapshot, type LiveChatSnapshot } from './liveChatState';

function makeProps(overrides: {
  snapshot?: LiveChatSnapshot;
  keyConfigured?: boolean;
  draftMessage?: string;
  onSend?: () => void;
  onCancel?: () => void;
  onNewChat?: () => void;
} = {}) {
  const providers = defaultProviders();
  return {
    selectedProvider: 'gemini' as const,
    currentProvider: providers[0],
    currentModel: defaultModels().gemini[0],
    currentKeyStatus: defaultKeyStatuses({ gemini: overrides.keyConfigured ?? true })[0],
    selectedFiles: [],
    fileProblems: [],
    effortsAsOf: '18.12.2026',
    snapshot: overrides.snapshot ?? emptyLiveChatSnapshot(),
    chatLabel: '',
    systemPrompt: '',
    selectedEffort: 'high',
    maxOutputTokens: 32768,
    draftMessage: overrides.draftMessage ?? '',
    onFilesChange: vi.fn(),
    onSend: overrides.onSend ?? vi.fn(),
    onCancel: overrides.onCancel ?? vi.fn(),
    onNewChat: overrides.onNewChat ?? vi.fn(),
  };
}

describe('LiveChatView', () => {
  it('zeigt leeren Zustand, sendet per Klick und Strg+Enter und warnt bei fehlendem Key', async () => {
    const user = userEvent.setup();
    const onSend = vi.fn();
    const { rerender } = render(LiveChatView, makeProps({ draftMessage: 'Hallo', onSend }));

    expect(screen.getByText(/Stelle eine Frage für eine direkte Streaming-Antwort/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Senden' }));
    expect(onSend).toHaveBeenCalledTimes(1);

    const input = screen.getByPlaceholderText(/Nachricht schreiben/);
    await user.click(input);
    await user.keyboard('{Control>}{Enter}{/Control}');
    expect(onSend).toHaveBeenCalledTimes(2);

    await rerender(makeProps({ keyConfigured: false, draftMessage: 'Hallo', onSend }));
    expect(screen.getByRole('button', { name: 'Senden' })).toBeDisabled();
    expect(screen.getByText(/kein API-Key hinterlegt/)).toBeInTheDocument();
  });

  it('zeigt Denkprozess, Streaming-Status mit Abbrechen-Button und „Neuer Chat“', async () => {
    const user = userEvent.setup();
    const onCancel = vi.fn();
    const onNewChat = vi.fn();
    const streamingSnap: LiveChatSnapshot = {
      sessionId: 'live/1',
      streaming: true,
      progress: 'Lade Datei 1/1 hoch: test.pdf',
      notice: null,
      turns: [
        {
          key: 'prompt-1',
          prompt: 'Erkläre SSE',
          text: '',
          thinking: 'Prüfe Spezifikation',
          model: 'gemini-4-carbon',
          finish: '',
          usage: null,
          error: '',
          secs: null,
          streaming: true,
        },
      ],
    };

    const { rerender } = render(LiveChatView, makeProps({ snapshot: streamingSnap, onCancel, onNewChat }));
    expect(screen.getByText('Denkt …')).toBeInTheDocument();
    expect(screen.getByText('Denkprozess')).toBeInTheDocument();
    expect(screen.getByText('Lade Datei 1/1 hoch: test.pdf')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Neuer Chat' })).toBeDisabled();

    await user.click(screen.getByRole('button', { name: 'Abbrechen' }));
    expect(onCancel).toHaveBeenCalledTimes(1);

    await rerender(
      makeProps({
        snapshot: {
          ...streamingSnap,
          streaming: false,
          progress: '',
          turns: [{ ...streamingSnap.turns[0], text: 'Fertige Antwort', finish: 'CANCELLED', streaming: false }],
        },
        onCancel,
        onNewChat,
      }),
    );
    expect(screen.getByText(/Antwort wurde abgebrochen/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Neuer Chat' }));
    expect(onNewChat).toHaveBeenCalledTimes(1);
  });
});
