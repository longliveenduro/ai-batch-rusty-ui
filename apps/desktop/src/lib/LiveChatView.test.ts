import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { defaultKeyStatuses, defaultModels, defaultProviders, setupTauriMocks } from '../test/tauriMock';
import type { StatusMessage } from './jobState';
import LiveChatView from './LiveChatView.svelte';
import { emptyLiveChatSnapshot, type LiveChatSnapshot, type LiveChatTurn } from './liveChatState';

function makeTurn(overrides: Partial<LiveChatTurn> = {}): LiveChatTurn {
  return {
    key: 'prompt-1',
    prompt: 'Erkläre SSE',
    text: 'Server-Sent Events',
    thinking: 'Denkprozess-Text',
    model: 'gemini-4-carbon',
    finish: 'STOP',
    usage: { input: 20, cached: 0, thinking: 5, output: 10, tool: 0 },
    error: '',
    secs: 2,
    files: [],
    streaming: false,
    ...overrides,
  };
}

function makeProps(overrides: {
  providerIndex?: number;
  snapshot?: LiveChatSnapshot;
  keyConfigured?: boolean;
  draftMessage?: string;
  chatLabel?: string;
  autoName?: boolean;
  geminiKeyConfigured?: boolean;
  labelNotice?: StatusMessage | null;
  selectedFiles?: string[];
  enablePromptCache?: boolean;
  enableCodeExecution?: boolean;
  onSend?: () => void;
  onCancel?: () => void;
  onNewChat?: () => void;
  onRetry?: () => void;
  onExportMarkdown?: () => void;
  onArtifactUpdated?: (rowKey: string, file: import('./api').RowFile) => void;
} = {}) {
  const providers = defaultProviders();
  const idx = overrides.providerIndex ?? 0;
  const spec = providers[idx];
  return {
    selectedProvider: spec.provider,
    currentProvider: spec,
    currentModel: defaultModels()[spec.provider][0],
    currentKeyStatus: defaultKeyStatuses({ [spec.provider]: overrides.keyConfigured ?? true })[idx],
    selectedFiles: overrides.selectedFiles ?? [],
    fileProblems: [],
    effortsAsOf: '18.12.2026',
    snapshot: overrides.snapshot ?? emptyLiveChatSnapshot(),
    autoName: overrides.autoName ?? false,
    geminiKeyConfigured: overrides.geminiKeyConfigured ?? false,
    nameSourceChars: 1500,
    labelNotice: overrides.labelNotice ?? null,
    chatLabel: overrides.chatLabel ?? '',
    systemPrompt: '',
    selectedEffort: 'high',
    maxOutputTokens: 32768,
    enablePromptCache: overrides.enablePromptCache ?? false,
    enableCodeExecution: overrides.enableCodeExecution ?? false,
    draftMessage: overrides.draftMessage ?? '',
    onFilesChange: vi.fn(),
    onSend: overrides.onSend ?? vi.fn(),
    onCancel: overrides.onCancel ?? vi.fn(),
    onNewChat: overrides.onNewChat ?? vi.fn(),
    onRetry: overrides.onRetry ?? vi.fn(),
    onExportMarkdown: overrides.onExportMarkdown ?? vi.fn(),
    onArtifactUpdated: overrides.onArtifactUpdated,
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
          files: [],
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

  it('kopiert gesamten Verlauf ohne Denkprozess, exportiert Markdown und zeigt Retry nur auf der letzten Runde', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    const onRetry = vi.fn();
    const onExportMarkdown = vi.fn();
    const snap: LiveChatSnapshot = {
      sessionId: 'live/42',
      streaming: false,
      progress: '',
      notice: null,
      turns: [
        makeTurn({ key: 'prompt-1', prompt: 'F1', text: 'A1', thinking: 'Secret 1' }),
        makeTurn({ key: 'prompt-2', prompt: 'F2', text: 'A2', thinking: 'Secret 2' }),
      ],
    };

    render(LiveChatView, makeProps({ snapshot: snap, chatLabel: 'Mein Chat', onRetry, onExportMarkdown }));

    expect(screen.getByText('Mein Chat')).toBeInTheDocument();
    const retryButtons = screen.getAllByRole('button', { name: 'Antwort neu generieren' });
    expect(retryButtons).toHaveLength(1);
    await user.click(retryButtons[0]);
    expect(onRetry).toHaveBeenCalledTimes(1);

    await user.click(screen.getByRole('button', { name: 'Gesamten Verlauf kopieren' }));
    expect(writeText).toHaveBeenCalledTimes(1);
    const copied = writeText.mock.calls[0][0] as string;
    expect(copied).toContain('# Mein Chat');
    expect(copied).toContain('## Runde 1 – Du');
    expect(copied).toContain('A2');
    expect(copied).not.toContain('Secret 1');

    await user.click(screen.getByRole('button', { name: 'Als Markdown exportieren' }));
    expect(onExportMarkdown).toHaveBeenCalledTimes(1);
  });

  it('schützt Entwurf und ungespeicherten Seed vor versehentlichem „Neuer Chat“', async () => {
    const user = userEvent.setup();
    const onNewChat = vi.fn();
    const { rerender } = render(LiveChatView, makeProps({ draftMessage: 'Unfertiger Text', onNewChat }));

    await user.click(screen.getByRole('button', { name: 'Neuer Chat' }));
    expect(screen.getByText('Getippten Entwurf verwerfen?')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Abbrechen' }));
    expect(onNewChat).not.toHaveBeenCalled();

    await user.click(screen.getByRole('button', { name: 'Neuer Chat' }));
    await user.click(screen.getByRole('button', { name: 'Verwerfen & neu' }));
    expect(onNewChat).toHaveBeenCalledTimes(1);

    // Ungespeicherter Seed ohne Entwurf
    onNewChat.mockClear();
    await rerender(
      makeProps({
        snapshot: { sessionId: null, streaming: false, progress: '', notice: null, turns: [makeTurn()] },
        onNewChat,
      }),
    );
    expect(screen.queryByRole('button', { name: 'Als Markdown exportieren' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Neuer Chat' }));
    expect(screen.getByText('Vorbereiteten Chat verwerfen?')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Verwerfen & neu' }));
    expect(onNewChat).toHaveBeenCalledTimes(1);
  });

  it('zeigt Multi-Turn-Thinking-Hinweis, erlaubt Ausblenden und setzt bei neuem Chat zurück', async () => {
    const user = userEvent.setup();
    const longTurns = Array.from({ length: 6 }, (_, idx) =>
      makeTurn({ key: `prompt-${idx + 1}` }),
    );
    const { rerender } = render(
      LiveChatView,
      makeProps({ snapshot: { sessionId: 'live/long-1', streaming: false, progress: '', notice: null, turns: longTurns } }),
    );

    expect(screen.getByText(/Langer Verlauf \(6 Runden/)).toBeInTheDocument();
    expect(screen.getByText(/Denk-Signaturen früherer Antworten/)).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Ausblenden' }));
    expect(screen.queryByText(/Langer Verlauf/)).not.toBeInTheDocument();

    // Wechsel auf anderen langen Chat blendet Hinweis wieder ein
    await rerender(
      makeProps({ snapshot: { sessionId: 'live/long-2', streaming: false, progress: '', notice: null, turns: longTurns } }),
    );
    expect(screen.getByText(/Langer Verlauf \(6 Runden/)).toBeInTheDocument();

    // Nur Gemini überträgt Signaturen früherer Runden
    await rerender(
      makeProps({ providerIndex: 1, snapshot: { sessionId: 'live/long-3', streaming: false, progress: '', notice: null, turns: longTurns } }),
    );
    expect(screen.getByText(/frühere Denkprozesse werden nicht erneut übertragen/)).toBeInTheDocument();
  });

  it('zeigt Auto-Naming-Placeholder, Cross-Provider-Hinweis und Label-Notice', async () => {
    const user = userEvent.setup();
    render(
      LiveChatView,
      makeProps({
        providerIndex: 1,
        autoName: true,
        geminiKeyConfigured: true,
        labelNotice: { kind: 'ok', text: 'Chat-Name aus dem ersten Prompt erzeugt: „Demo“.' },
      }),
    );

    expect(screen.getByText('Chat-Name aus dem ersten Prompt erzeugt: „Demo“.')).toBeInTheDocument();
    await user.click(screen.getByText('Dateien, Systemanweisung & Optionen').closest('summary')!);
    expect(screen.getByLabelText('Chat-Name (optional)')).toHaveAttribute(
      'placeholder',
      'automatisch aus dem Prompt',
    );
    expect(screen.getByText(/geht dafür an Google.*OpenAI-Chat/)).toBeInTheDocument();
  });

  it('blendet Cache- und Code-Ausführungs-Optionen anbieterabhängig ein und aktualisiert die Summary', async () => {
    const user = userEvent.setup();
    const { rerender } = render(
      LiveChatView,
      makeProps({ providerIndex: 0, enablePromptCache: true, enableCodeExecution: true }),
    );
    expect(
      screen.getByText('Denktiefe: high · Cache (5 Min.) · Code-Ausführung'),
    ).toBeInTheDocument();
    await user.click(screen.getByText('Dateien, Systemanweisung & Optionen').closest('summary')!);
    expect(screen.getByRole('checkbox', { name: /Bilder erzeugen lassen/ })).toBeChecked();
    expect(
      screen.getByRole('checkbox', { name: /Implizites Prompt-Caching nutzen/ }),
    ).toBeChecked();
    expect(screen.getByText(/ab 4\.096 Token/)).toBeInTheDocument();

    // OpenAI: keine Toggles
    await rerender(
      makeProps({ providerIndex: 1, enablePromptCache: true, enableCodeExecution: true }),
    );
    expect(screen.queryByRole('checkbox', { name: /Prompt-Cache/ })).not.toBeInTheDocument();
    expect(screen.queryByRole('checkbox', { name: /erzeugen lassen/ })).not.toBeInTheDocument();
    expect(screen.getByText('Denktiefe: high')).toBeInTheDocument();

    // Claude: Prompt-Cache (1h) & Code-Ausführung
    await rerender(
      makeProps({ providerIndex: 2, enablePromptCache: true, enableCodeExecution: true }),
    );
    expect(screen.getByText('Denktiefe: high · Cache (1h) · Code-Ausführung')).toBeInTheDocument();
    expect(screen.getByRole('checkbox', { name: /Prompt-Cache halten/ })).toBeChecked();
    const claudeCodeCheckbox = screen.getByRole('checkbox', { name: /Dateien erzeugen lassen/ });
    expect(claudeCodeCheckbox).toBeChecked();
    expect(claudeCodeCheckbox.closest('label')).toHaveAttribute(
      'title',
      expect.stringContaining('$OUTPUT_DIR'),
    );
    expect(screen.getByText(/oberster Ebene in \$OUTPUT_DIR/)).toBeInTheDocument();
    expect(screen.getByText(/Kostenhinweis \(Container-Upload\)/)).toBeInTheDocument();
    expect(screen.getByText(/Sandbox-Analysedateien/)).toBeInTheDocument();
    expect(claudeCodeCheckbox.closest('label')).toHaveAttribute(
      'title',
      expect.stringContaining('Container-Abrechnung'),
    );

    // Claude mit angehängten Analysedateien -> hervorgehobene Warnbox
    await rerender(
      makeProps({
        providerIndex: 2,
        selectedFiles: ['/tmp/daten.csv', '/tmp/umsatz.xlsx', '/tmp/bericht.pdf'],
        enablePromptCache: true,
        enableCodeExecution: true,
      }),
    );
    expect(screen.getByText(/2 Analysedatei\(en\) für Sandbox-Upload erkannt:/)).toBeInTheDocument();
    expect(
      screen.getByText(/2 Analysedatei\(en\) für Sandbox-Upload erkannt:/).closest('.notice'),
    ).toHaveClass('notice', 'warn');

    // Claude mit deaktivierter Code-Ausführung: Inline-Hinweise verborgen, Tooltip bleibt
    await rerender(
      makeProps({
        providerIndex: 2,
        selectedFiles: ['/tmp/daten.csv'],
        enablePromptCache: true,
        enableCodeExecution: false,
      }),
    );
    expect(screen.queryByText(/oberster Ebene in \$OUTPUT_DIR/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Kostenhinweis \(Container-Upload\)/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Sandbox-Analysedateien/)).not.toBeInTheDocument();
    expect(
      screen.getByRole('checkbox', { name: /Dateien erzeugen lassen/ }).closest('label'),
    ).toHaveAttribute('title', expect.stringContaining('$OUTPUT_DIR'));

    // Gemini mit aktivierter Code-Ausführung: kein $OUTPUT_DIR- oder Container-Kostenhinweis
    await rerender(
      makeProps({ providerIndex: 0, selectedFiles: ['/tmp/daten.csv'], enableCodeExecution: true }),
    );
    expect(screen.queryByText(/oberster Ebene in \$OUTPUT_DIR/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Kostenhinweis \(Container-Upload\)/)).not.toBeInTheDocument();
  });

  it('rendert Artefakt-Karten (Bild, Office, Fehler) und Tool-Token in LiveChatTurnCard', async () => {
    setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'read_artifact_preview') {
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
    const origCreate = URL.createObjectURL;
    Object.defineProperty(URL, 'createObjectURL', {
      configurable: true,
      value: () => 'blob:live-art',
    });
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true,
      value: vi.fn(),
    });
    try {
      const snap: LiveChatSnapshot = {
        sessionId: 'live/art-1',
        streaming: false,
        progress: '',
        notice: null,
        turns: [
          makeTurn({
            text: '',
            usage: { input: 100, cached: 10, thinking: 5, output: 20, tool: 42 },
            files: [
              {
                id: 'img-1',
                name: 'plot.png',
                path: 'artifacts/live/art-1/prompt-1/img-1/plot.png',
                size: 512,
                error: null,
              },
              {
                id: 'err-1',
                name: 'fehlt.xlsx',
                path: null,
                size: null,
                error: 'Download HTTP 404',
              },
            ],
          }),
        ],
      };

      render(LiveChatView, makeProps({ snapshot: snap }));
      expect(await screen.findByRole('img', { name: 'plot.png' })).toHaveAttribute(
        'src',
        'blob:live-art',
      );
      expect(screen.getByText('Download HTTP 404')).toBeInTheDocument();
      expect(screen.getByText(/Tool 42/)).toBeInTheDocument();
    } finally {
      Object.defineProperty(URL, 'createObjectURL', { configurable: true, value: origCreate });
    }
  });

  it('bietet „Erneut herunterladen“ nur bei Claude außerhalb des Streamings an und leitet Updates weiter', async () => {
    const user = userEvent.setup();
    const onArtifactUpdated = vi.fn();
    const healed = {
      id: 'cl-err',
      name: 'chart.png',
      path: 'artifacts/live/cl-1/prompt-1/cl-err/chart.png',
      size: 100,
      error: null,
    };
    setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'retry_artifact_download') return healed;
        return undefined;
      },
    });
    const failedSnap: LiveChatSnapshot = {
      sessionId: 'live/cl-1',
      streaming: false,
      progress: '',
      notice: null,
      turns: [
        makeTurn({
          files: [
            {
              id: 'cl-err',
              name: 'chart.png',
              path: null,
              size: null,
              error: 'HTTP 500',
            },
          ],
        }),
      ],
    };

    const { rerender } = render(
      LiveChatView,
      makeProps({ providerIndex: 0, snapshot: failedSnap, onArtifactUpdated }),
    );
    expect(screen.queryByRole('button', { name: 'Erneut herunterladen' })).not.toBeInTheDocument();

    await rerender(
      makeProps({
        providerIndex: 2,
        snapshot: { ...failedSnap, streaming: true },
        onArtifactUpdated,
      }),
    );
    expect(screen.queryByRole('button', { name: 'Erneut herunterladen' })).not.toBeInTheDocument();

    await rerender(makeProps({ providerIndex: 2, snapshot: failedSnap, onArtifactUpdated }));
    await user.click(screen.getByRole('button', { name: 'Erneut herunterladen' }));
    expect(onArtifactUpdated).toHaveBeenCalledWith('prompt-1', healed);
  });

  it('zeigt Badge und Warnhinweis bei PAUSE_TURN', () => {
    render(
      LiveChatView,
      makeProps({
        providerIndex: 2,
        snapshot: {
          sessionId: 'live/pause-1',
          streaming: false,
          progress: '',
          notice: null,
          turns: [makeTurn({ model: 'claude-sonnet-5-5', finish: 'PAUSE_TURN', text: 'Zwischenstand' })],
        },
      }),
    );
    expect(screen.getByText('Pausiert')).toBeInTheDocument();
    expect(screen.getByText(/nach dem Fortsetzungslimit pausiert/)).toBeInTheDocument();
  });

  it('blendet labelNotice und snapshot.notice beim Zurücksetzen aus und erhält Rundenhinweise', async () => {
    const baseSnapshot: LiveChatSnapshot = {
      sessionId: 'live/notice-1',
      streaming: false,
      progress: '',
      notice: { kind: 'warn', text: 'Antwort abgebrochen – bisheriger Stand wurde gespeichert.' },
      turns: [makeTurn({ text: 'Teilantwort', finish: 'CANCELLED' })],
    };
    const { rerender } = render(
      LiveChatView,
      makeProps({
        snapshot: baseSnapshot,
        labelNotice: { kind: 'ok', text: 'Chat-Name aus dem ersten Prompt erzeugt: „Demo“.' },
      }),
    );

    expect(
      screen.getByText('Chat-Name aus dem ersten Prompt erzeugt: „Demo“.'),
    ).toBeInTheDocument();
    expect(
      screen.getByText('Antwort abgebrochen – bisheriger Stand wurde gespeichert.'),
    ).toBeInTheDocument();
    expect(screen.getByText(/Die Antwort wurde abgebrochen/)).toBeInTheDocument();

    await rerender(
      makeProps({
        snapshot: { ...baseSnapshot, notice: null },
        labelNotice: null,
      }),
    );

    expect(
      screen.queryByText('Chat-Name aus dem ersten Prompt erzeugt: „Demo“.'),
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText('Antwort abgebrochen – bisheriger Stand wurde gespeichert.'),
    ).not.toBeInTheDocument();
    expect(screen.getByText('Teilantwort')).toBeInTheDocument();
    expect(screen.getByText(/Die Antwort wurde abgebrochen/)).toBeInTheDocument();
  });
});
