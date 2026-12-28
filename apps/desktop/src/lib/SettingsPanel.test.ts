import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import SettingsPanel from './SettingsPanel.svelte';
import { defaultAppInfo, defaultKeyStatuses, defaultProviders } from '../test/tauriMock';

describe('SettingsPanel', () => {
  it('zeigt Key-Status-Tabelle und leert das Passwortfeld nur bei erfolgreichem Speichern', async () => {
    const user = userEvent.setup();
    const onSaveKey = vi
      .fn<(_provider: 'gemini' | 'openai' | 'claude', _value: string) => Promise<boolean>>()
      .mockResolvedValueOnce(false)
      .mockResolvedValueOnce(true);
    const onDeleteKey = vi.fn();

    render(SettingsPanel, {
      providers: defaultProviders(),
      keyStatuses: defaultKeyStatuses({ gemini: true, openai: false, claude: true }),
      appInfo: defaultAppInfo(),
      settingsMessage: null,
      notificationsEnabled: true,
      onNotificationsEnabledChange: vi.fn(),
      onSaveKey,
      onDeleteKey,
      onImportLegacy: vi.fn(),
    });

    const table = screen.getAllByRole('table')[0];
    expect(within(table).getAllByText('keyring')).toHaveLength(2);
    expect(within(table).getByText('fehlt')).toBeInTheDocument();

    const providerSelect = screen.getByLabelText('Anbieter');
    const keyInput = screen.getByLabelText('API-Key');
    await user.selectOptions(providerSelect, 'openai');
    await user.type(keyInput, 'sk-test-secret');

    // Fehlerfall: Eingabe bleibt erhalten
    await user.click(screen.getByRole('button', { name: 'Im Schlüsselbund speichern' }));
    expect(onSaveKey).toHaveBeenNthCalledWith(1, 'openai', 'sk-test-secret');
    expect(keyInput).toHaveValue('sk-test-secret');

    // Erfolgsfall: Eingabe wird geleert
    await user.click(screen.getByRole('button', { name: 'Im Schlüsselbund speichern' }));
    expect(onSaveKey).toHaveBeenNthCalledWith(2, 'openai', 'sk-test-secret');
    expect(keyInput).toHaveValue('');

    await user.click(screen.getByRole('button', { name: 'Entfernen' }));
    expect(onDeleteKey).toHaveBeenCalledWith('openai');
  });

  it('steuert den Legacy-Import und zeigt Statusmeldung sowie lokale Pfade', async () => {
    const user = userEvent.setup();
    const onImportLegacy = vi.fn();
    const appInfo = defaultAppInfo();

    const { rerender } = render(SettingsPanel, {
      providers: defaultProviders(),
      keyStatuses: defaultKeyStatuses(),
      appInfo,
      settingsMessage: { kind: 'ok', text: 'Import abgeschlossen.' },
      notificationsEnabled: true,
      onNotificationsEnabledChange: vi.fn(),
      onSaveKey: vi.fn().mockResolvedValue(true),
      onDeleteKey: vi.fn(),
      onImportLegacy,
    });

    const importBtn = screen.getByRole('button', { name: 'Nach SQLite importieren' });
    const pathInput = screen.getByLabelText(/Pfad zu/);
    expect(importBtn).toBeDisabled();

    await user.type(pathInput, '   ');
    expect(importBtn).toBeDisabled();

    await user.clear(pathInput);
    await user.type(pathInput, '  /tmp/batch_jobs.json  ');
    expect(importBtn).toBeEnabled();
    await user.click(importBtn);
    expect(onImportLegacy).toHaveBeenCalledWith('/tmp/batch_jobs.json');

    expect(screen.getByText('Import abgeschlossen.')).toHaveClass('notice', 'ok');
    expect(screen.getByText(appInfo.config_dir)).toBeInTheDocument();
    expect(screen.getByText(appInfo.prices_file)).toBeInTheDocument();
    expect(screen.getByText(appInfo.db_file)).toBeInTheDocument();

    await rerender({
      providers: defaultProviders(),
      keyStatuses: defaultKeyStatuses(),
      appInfo: null,
      settingsMessage: { kind: 'err', text: 'Fehler beim Lesen.' },
      notificationsEnabled: false,
      onNotificationsEnabledChange: vi.fn(),
      onSaveKey: vi.fn().mockResolvedValue(true),
      onDeleteKey: vi.fn(),
      onImportLegacy,
    });

    expect(screen.getByText('Fehler beim Lesen.')).toHaveClass('notice', 'err');
    expect(screen.queryByText('Lokale Pfade')).not.toBeInTheDocument();
  });

  it('zeigt den Google-AI-Pro-Hinweis ausschließlich bei ausgewähltem Gemini-Anbieter ohne externen Link', async () => {
    const user = userEvent.setup();

    render(SettingsPanel, {
      providers: defaultProviders(),
      keyStatuses: defaultKeyStatuses(),
      appInfo: defaultAppInfo(),
      settingsMessage: null,
      notificationsEnabled: true,
      onNotificationsEnabledChange: vi.fn(),
      onSaveKey: vi.fn().mockResolvedValue(true),
      onDeleteKey: vi.fn(),
      onImportLegacy: vi.fn(),
    });

    const hint = screen.getByTestId('gemini-pro-hint');
    expect(hint).toHaveTextContent('Google AI Pro');
    expect(hint).toHaveTextContent('10-USD-Credits');
    expect(hint).toHaveTextContent('aistudio.google.com');
    expect(hint).toHaveTextContent('API-Key');
    expect(within(hint).queryByRole('link')).not.toBeInTheDocument();

    const providerSelect = screen.getByLabelText('Anbieter');
    await user.selectOptions(providerSelect, 'openai');
    expect(screen.queryByTestId('gemini-pro-hint')).not.toBeInTheDocument();

    await user.selectOptions(providerSelect, 'claude');
    expect(screen.queryByTestId('gemini-pro-hint')).not.toBeInTheDocument();

    await user.selectOptions(providerSelect, 'gemini');
    expect(screen.getByTestId('gemini-pro-hint')).toBeInTheDocument();
  });

  it('bindet Desktop-Benachrichtigungen ein und leitet Toggle-Änderungen weiter', async () => {
    const user = userEvent.setup();
    const onNotificationsEnabledChange = vi.fn();

    render(SettingsPanel, {
      providers: defaultProviders(),
      keyStatuses: defaultKeyStatuses(),
      appInfo: defaultAppInfo(),
      settingsMessage: null,
      notificationsEnabled: true,
      onNotificationsEnabledChange,
      onSaveKey: vi.fn().mockResolvedValue(true),
      onDeleteKey: vi.fn(),
      onImportLegacy: vi.fn(),
    });

    const checkbox = screen.getByRole('checkbox', {
      name: 'Desktop-Benachrichtigungen bei Job-Abschluss aktivieren',
    });
    expect(checkbox).toBeChecked();
    await user.click(checkbox);
    expect(onNotificationsEnabledChange).toHaveBeenCalledWith(false);
  });
});
