import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import FilePicker from './FilePicker.svelte';
import { openDialogMock, setupTauriMocks } from '../test/tauriMock';

describe('FilePicker', () => {
  it('zeigt den Leerzustand ohne „Alle entfernen“-Button', () => {
    render(FilePicker, {
      files: [],
      problems: [],
      providerName: 'Gemini',
      filesHint: 'PDF, Text',
      onChange: vi.fn(),
    });

    expect(screen.getByText(/Keine Datei angehängt/i)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Alle entfernen' })).not.toBeInTheDocument();
  });

  it('dedupliziert neu ausgewählte Dateien und ignoriert Abbruch im Dialog', async () => {
    const user = userEvent.setup();
    const tauri = setupTauriMocks({ dialogResult: null });
    const onChange = vi.fn();

    render(FilePicker, {
      files: ['/tmp/a.pdf'],
      problems: [],
      providerName: 'Gemini',
      filesHint: 'PDF, Text',
      onChange,
    });

    expect(screen.getByText('a.pdf')).toBeInTheDocument();
    expect(screen.getByText('/tmp/a.pdf')).toBeInTheDocument();
    expect(screen.getByText(/Alle 1 Dateityp\(en\) werden von Gemini akzeptiert\./)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(onChange).not.toHaveBeenCalled();

    tauri.setDialogResult(['/tmp/a.pdf', '/tmp/b.txt', '/tmp/b.txt']);
    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(onChange).toHaveBeenCalledWith(['/tmp/a.pdf', '/tmp/b.txt']);
  });

  it('zeigt Dialogfehler sowie Validierungsprobleme und unterstützt Entfernen', async () => {
    const user = userEvent.setup();
    setupTauriMocks();
    openDialogMock.mockRejectedValueOnce(new Error('Dialog fehlgeschlagen'));
    const onChange = vi.fn();

    render(FilePicker, {
      files: ['/tmp/a.pdf', '/tmp/b.zip'],
      problems: ['Problem 1', 'Problem 2'],
      providerName: 'Gemini',
      filesHint: 'PDF, Text',
      onChange,
    });

    expect(screen.getByText('Problem 1')).toBeInTheDocument();
    expect(screen.getByText('Problem 2')).toBeInTheDocument();
    expect(screen.queryByText(/werden von Gemini akzeptiert/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(await screen.findByText(/Dialog fehlgeschlagen/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'a.pdf entfernen' }));
    expect(onChange).toHaveBeenCalledWith(['/tmp/b.zip']);

    await user.click(screen.getByRole('button', { name: 'Alle entfernen' }));
    expect(onChange).toHaveBeenCalledWith([]);
  });

  it('öffnet den Google-Drive-Picker und dedupliziert importierte Pfade', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    setupTauriMocks({
      onInvoke(cmd) {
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
              id: '1DrivePdfId123',
              name: 'DriveHandbuch.pdf',
              mime_type: 'application/pdf',
              kind: 'pdf',
              modified_time: null,
              size: 100,
              will_export_as_pdf: false,
            },
          ];
        }
        if (cmd === 'drive_import_files') {
          return {
            imported: [
              {
                file_id: '1DrivePdfId123',
                name: 'DriveHandbuch.pdf',
                local_path: '/tmp/drive-imports/1DrivePdfId123/DriveHandbuch.pdf',
                mime_type: 'application/pdf',
                exported_as_pdf: false,
                size: 100,
              },
            ],
            errors: [],
          };
        }
        return undefined;
      },
    });

    render(FilePicker, {
      files: ['/tmp/local.pdf'],
      problems: [],
      providerName: 'Gemini',
      filesHint: 'PDF, Text',
      onChange,
    });

    await user.click(screen.getByRole('button', { name: 'Aus Google Drive…' }));
    await user.click(await screen.findByRole('checkbox', { name: /DriveHandbuch\.pdf/ }));
    await user.click(screen.getByRole('button', { name: 'Auswahl hinzufügen (1)' }));
    expect(onChange).toHaveBeenCalledWith([
      '/tmp/local.pdf',
      '/tmp/drive-imports/1DrivePdfId123/DriveHandbuch.pdf',
    ]);
  });
});
