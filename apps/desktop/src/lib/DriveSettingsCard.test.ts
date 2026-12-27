import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import DriveSettingsCard from './DriveSettingsCard.svelte';
import { setupTauriMocks } from '../test/tauriMock';

describe('DriveSettingsCard', () => {
  it('verwaltet credentials.json, Verbindung und Trennen im Schlüsselbund', async () => {
    const user = userEvent.setup();
    let status = {
      credentials_configured: false,
      credentials_path: '/home/test/.config/ai-batch-rusty-ui/credentials.json',
      credentials_error: null as string | null,
      connected: false,
      token_expired: false,
    };

    setupTauriMocks({
      dialogResult: '/tmp/credentials.json',
      onInvoke(cmd) {
        if (cmd === 'drive_status') return { ...status };
        if (cmd === 'drive_install_credentials') {
          status = { ...status, credentials_configured: true };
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
    expect(await within(card).findByText('eingerichtet')).toBeInTheDocument();

    await user.click(within(card).getByRole('button', { name: 'Mit Google Drive verbinden' }));
    expect(await within(card).findByText('verbunden')).toBeInTheDocument();

    await user.click(within(card).getByRole('button', { name: 'Trennen' }));
    expect(await within(card).findByText('nicht angemeldet')).toBeInTheDocument();
  });
});
