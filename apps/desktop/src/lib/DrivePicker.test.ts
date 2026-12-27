import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import DrivePicker from './DrivePicker.svelte';
import { setupTauriMocks } from '../test/tauriMock';

describe('DrivePicker', () => {
  it('führt von fehlender credentials.json über Installation und Anmeldung bis zum Import', async () => {
    const user = userEvent.setup();
    let status = {
      credentials_configured: false,
      credentials_path: '/home/test/.config/ai-batch-rusty-ui/credentials.json',
      credentials_error: null as string | null,
      connected: false,
      token_expired: false,
    };
    const onImported = vi.fn();
    const onClose = vi.fn();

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
        if (cmd === 'drive_list_files') {
          return [
            {
              id: '1PdfFileId123',
              name: 'Bericht.pdf',
              mime_type: 'application/pdf',
              kind: 'pdf',
              modified_time: '2026-12-27T10:00:00Z',
              size: 1024,
              will_export_as_pdf: false,
            },
            {
              id: '1DocFileId123',
              name: 'Protokoll',
              mime_type: 'application/vnd.google-apps.document',
              kind: 'google_doc',
              modified_time: '2026-12-27T11:00:00Z',
              size: null,
              will_export_as_pdf: true,
            },
          ];
        }
        if (cmd === 'drive_import_files') {
          return {
            imported: [
              {
                file_id: '1DocFileId123',
                name: 'Protokoll.pdf',
                local_path: '/tmp/drive-imports/1DocFileId123/Protokoll.pdf',
                mime_type: 'application/vnd.google-apps.document',
                exported_as_pdf: true,
                size: 2048,
              },
            ],
            errors: ['„Ordner“ kann nicht exportiert werden.'],
          };
        }
        return undefined;
      },
    });

    render(DrivePicker, { onImported, onClose });
    await user.click(await screen.findByRole('button', { name: 'credentials.json auswählen…' }));
    await user.click(await screen.findByRole('button', { name: 'Mit Google Drive verbinden' }));

    expect(await screen.findByText('Bericht.pdf')).toBeInTheDocument();
    expect(screen.getByText('PDF-Export')).toBeInTheDocument();

    await user.click(screen.getByRole('checkbox', { name: /Protokoll/ }));
    await user.type(screen.getByLabelText(/Oder Drive-Links/), 'id-folder-1234');
    await user.click(screen.getByRole('button', { name: 'Auswahl hinzufügen (2)' }));

    await waitFor(() =>
      expect(onImported).toHaveBeenCalledWith(['/tmp/drive-imports/1DocFileId123/Protokoll.pdf']),
    );
    expect(screen.getByText('„Ordner“ kann nicht exportiert werden.')).toBeInTheDocument();
  });

  it('wechselt bei invalid_grant auf „Im Browser neu anmelden“ statt selbst den Browser zu öffnen', async () => {
    const user = userEvent.setup();
    let status = {
      credentials_configured: true,
      credentials_path: '/home/test/.config/ai-batch-rusty-ui/credentials.json',
      credentials_error: null,
      connected: true,
      token_expired: false,
    };

    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'drive_status') return { ...status };
        if (cmd === 'drive_list_files') {
          status = { ...status, connected: false };
          throw new Error('Token abgelaufen (Status „Testing“, 7 Tage).');
        }
        return undefined;
      },
    });

    render(DrivePicker, { onImported: vi.fn(), onClose: vi.fn() });
    expect(await screen.findByText(/Status „Testing“/)).toBeInTheDocument();
    expect(await screen.findByRole('button', { name: 'Im Browser neu anmelden' })).toBeInTheDocument();
    expect(tauri.calls.some((c) => c.cmd === 'drive_connect')).toBe(false);

    await user.click(screen.getByRole('button', { name: 'Schließen' }));
  });
});
