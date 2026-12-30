import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import DriveSetupWizard from './DriveSetupWizard.svelte';
import { defaultDriveStatus, setupTauriMocks } from '../test/tauriMock';

describe('DriveSetupWizard', () => {
  it('erkennt lokale Kandidaten automatisch, übernimmt sie per Klick und öffnet Setup-Direktlinks', async () => {
    const user = userEvent.setup();
    const onConfigured = vi.fn();
    const installed = {
      ...defaultDriveStatus(),
      credentials_configured: true,
      credentials_source: 'file' as const,
      custom_credentials_present: true,
    };

    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'drive_discover_credentials') {
          return [
            {
              path: '/home/test/Downloads/client_secret_123.json',
              file_name: 'client_secret_123.json',
              source_label: 'Downloads',
              client_id_preview: '1234567890…usercontent.com',
              project_id: 'demo-proj',
              modified_secs: 1_798_367_400,
            },
          ];
        }
        if (cmd === 'drive_install_credentials') return installed;
        if (cmd === 'drive_open_setup_page') return null;
        return undefined;
      },
    });

    render(DriveSetupWizard, { status: defaultDriveStatus(), onConfigured });
    expect(await screen.findByText('client_secret_123.json')).toBeInTheDocument();
    expect(screen.getByText('Downloads')).toBeInTheDocument();
    expect(screen.getByText('demo-proj')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /4\. Desktop-OAuth-Client anlegen/ }));
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_open_setup_page',
      args: { page: 'auth_platform_clients' },
    });

    await user.click(screen.getByRole('button', { name: 'Übernehmen' }));
    await waitFor(() =>
      expect(onConfigured).toHaveBeenCalledWith(
        installed,
        expect.stringContaining('client_secret_123.json'),
      ),
    );
  });

  it('speichert Client-ID & Secret und leert das Secret-Feld nach Erfolg', async () => {
    const user = userEvent.setup();
    const onConfigured = vi.fn();
    const installed = {
      ...defaultDriveStatus(),
      credentials_configured: true,
      credentials_source: 'file' as const,
      custom_credentials_present: true,
    };

    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'drive_install_credentials_pair') return installed;
        return undefined;
      },
    });

    render(DriveSetupWizard, { status: defaultDriveStatus(), onConfigured });
    const saveBtn = screen.getByRole('button', { name: 'Speichern (credentials.json erzeugen)' });
    expect(saveBtn).toBeDisabled();

    await user.type(screen.getByLabelText('OAuth Client-ID'), '12345.apps.googleusercontent.com');
    const secretInput = screen.getByLabelText('Client-Secret');
    await user.type(secretInput, 'GOCSPX-DummySecret123');
    await user.type(screen.getByLabelText('Projekt-ID (optional)'), 'mein-projekt');
    expect(saveBtn).toBeEnabled();

    await user.click(saveBtn);
    await waitFor(() => expect(onConfigured).toHaveBeenCalledWith(installed, expect.any(String)));
    expect(secretInput).toHaveValue('');
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_install_credentials_pair',
      args: {
        clientId: '12345.apps.googleusercontent.com',
        clientSecret: 'GOCSPX-DummySecret123',
        projectId: 'mein-projekt',
      },
    });
  });

  it('unterstützt JSON-Paste, Drag-and-Drop und den klassischen Dateidialog', async () => {
    const user = userEvent.setup();
    const onConfigured = vi.fn();
    const installed = {
      ...defaultDriveStatus(),
      credentials_configured: true,
      credentials_source: 'file' as const,
      custom_credentials_present: true,
    };

    const tauri = setupTauriMocks({
      dialogResult: '/tmp/picked-creds.json',
      onInvoke(cmd) {
        if (cmd === 'drive_install_credentials_json') return installed;
        if (cmd === 'drive_install_credentials') return installed;
        return undefined;
      },
    });

    render(DriveSetupWizard, { status: defaultDriveStatus(), compact: true, onConfigured });
    await user.click(screen.getByRole('tab', { name: 'JSON einfügen' }));

    const textarea = screen.getByLabelText(/JSON-Inhalt einfügen/);
    const droppedPayload = '{"installed":{"client_id":"drop-id","client_secret":"GOCSPX-drop"}}';
    const fakeFile = { text: async () => droppedPayload };
    await fireEvent.drop(textarea, { dataTransfer: { files: [fakeFile] } });
    await waitFor(() => expect(textarea).toHaveValue(droppedPayload));

    await user.click(screen.getByRole('button', { name: 'JSON prüfen & speichern' }));
    await waitFor(() =>
      expect(tauri.calls).toContainEqual({
        cmd: 'drive_install_credentials_json',
        args: { rawJson: droppedPayload },
      }),
    );

    await user.click(screen.getByRole('button', { name: 'credentials.json auswählen…' }));
    await waitFor(() =>
      expect(tauri.calls).toContainEqual({
        cmd: 'drive_install_credentials',
        args: { sourcePath: '/tmp/picked-creds.json' },
      }),
    );
  });
});
