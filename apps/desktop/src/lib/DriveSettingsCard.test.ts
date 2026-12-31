import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import DriveSettingsCard from './DriveSettingsCard.svelte';
import type { DriveStatus } from './drive';
import { defaultDriveStatus, setupTauriMocks } from '../test/tauriMock';

describe('DriveSettingsCard', () => {
  it('verwaltet credentials.json, Verbindung und Trennen im Schlüsselbund', async () => {
    const user = userEvent.setup();
    let status = defaultDriveStatus();

    setupTauriMocks({
      dialogResult: '/tmp/credentials.json',
      onInvoke(cmd) {
        if (cmd === 'drive_status') return { ...status };
        if (cmd === 'drive_install_credentials') {
          status = {
            ...status,
            credentials_configured: true,
            credentials_source: 'file' as const,
            custom_credentials_present: true,
          };
          return { ...status };
        }
        if (cmd === 'drive_connect') {
          status = { ...status, connected: true, token_expired: false };
          return { ...status };
        }
        if (cmd === 'drive_disconnect') {
          status = { ...status, connected: false, token_expired: false };
          return { ...status };
        }
        return undefined;
      },
    });

    render(DriveSettingsCard);
    const card = screen.getByTestId('drive-settings-card');
    expect(await within(card).findByText('fehlt')).toBeInTheDocument();

    await user.click(within(card).getByRole('button', { name: 'credentials.json auswählen…' }));
    expect(await within(card).findByText('eigene Datei')).toBeInTheDocument();

    await user.click(within(card).getByRole('button', { name: 'Mit Google Drive verbinden' }));
    expect(await within(card).findByText('verbunden')).toBeInTheDocument();

    await user.click(within(card).getByRole('button', { name: 'Trennen' }));
    expect(await within(card).findByText('nicht angemeldet')).toBeInTheDocument();
  });

  it('unterstützt eingebauten App-Client, eigenen Override und Zurücksetzen', async () => {
    const user = userEvent.setup();
    let status: DriveStatus = {
      ...defaultDriveStatus(),
      credentials_configured: true,
      credentials_source: 'embedded',
      embedded_credentials_available: true,
    };

    setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'drive_status') return { ...status };
        if (cmd === 'drive_install_credentials_pair') {
          status = {
            ...status,
            credentials_configured: true,
            credentials_source: 'file' as const,
            custom_credentials_present: true,
            connected: false,
          };
          return { ...status };
        }
        if (cmd === 'drive_remove_credentials') {
          status = {
            ...status,
            credentials_configured: true,
            credentials_source: 'embedded' as const,
            custom_credentials_present: false,
            connected: false,
          };
          return { ...status };
        }
        return undefined;
      },
    });

    render(DriveSettingsCard);
    const card = screen.getByTestId('drive-settings-card');
    expect(await within(card).findByText('integriert')).toBeInTheDocument();
    expect(within(card).getByRole('button', { name: 'Mit Google Drive verbinden' })).toBeEnabled();

    await user.click(within(card).getByRole('button', { name: 'Eigene Credentials nutzen…' }));
    await user.type(within(card).getByLabelText('OAuth Client-ID'), 'custom.apps.googleusercontent.com');
    await user.type(within(card).getByLabelText('Client-Secret'), 'GOCSPX-Custom123');
    await user.click(
      within(card).getByRole('button', { name: 'Speichern (credentials.json erzeugen)' }),
    );
    expect(await within(card).findByText('eigene Datei')).toBeInTheDocument();

    await user.click(
      within(card).getByRole('button', { name: 'Auf integrierten Client zurücksetzen' }),
    );
    expect(await within(card).findByText('integriert')).toBeInTheDocument();
  });
});
