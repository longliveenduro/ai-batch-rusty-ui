import { describe, expect, it } from 'vitest';
import {
  collectDriveRefs,
  connectDrive,
  disconnectDrive,
  driveConnectLabel,
  driveKindLabel,
  formatDriveDate,
  getDriveStatus,
  importDriveFiles,
  installDriveCredentials,
  isDriveReady,
  listDriveFiles,
  pickDriveCredentialsFile,
  shortDriveId,
} from './drive';
import { disableTauriRuntime, openDialogMock, setupTauriMocks } from '../test/tauriMock';

describe('drive – Helfer und Browser-Mock-Fallbacks', () => {
  it('formatiert Typen, Kurz-IDs, Daten und dedupliziert Referenzen', () => {
    expect(driveKindLabel('pdf')).toBe('PDF');
    expect(driveKindLabel('google_doc')).toBe('Google Doc');
    expect(driveKindLabel('google_slides')).toBe('Google Slides');
    expect(driveKindLabel('google_sheets')).toBe('Google Sheets');
    expect(driveKindLabel('other')).toBe('Datei');
    expect(shortDriveId('1abcdef123456')).toBe('1abcde');
    expect(formatDriveDate(null)).toBe('');
    expect(formatDriveDate('kein-datum')).toBe('kein-datum');
    expect(formatDriveDate('2026-12-27T10:30:00Z')).toContain('2026');
    expect(collectDriveRefs(['id-1', 'id-2'], ' id-2 \n\n https://drive.google.com/file/d/id-3/view ')).toEqual([
      'id-1',
      'id-2',
      'https://drive.google.com/file/d/id-3/view',
    ]);
    expect(isDriveReady({ credentials_configured: true, credentials_path: 'x', credentials_error: null, connected: true, token_expired: false })).toBe(true);
    expect(driveConnectLabel({ credentials_configured: true, credentials_path: 'x', credentials_error: null, connected: true, token_expired: true }, false)).toBe('Im Browser neu anmelden');
    expect(driveConnectLabel(null, true)).toBe('Im Browser neu anmelden');
    expect(driveConnectLabel(null, false)).toBe('Mit Google Drive verbinden');
  });

  it('liefert im Browser-Mock sicheren Status und Desktop-only-Fehler', async () => {
    disableTauriRuntime();
    const status = await getDriveStatus();
    expect(status.credentials_configured).toBe(false);
    await expect(pickDriveCredentialsFile()).rejects.toThrow(/Desktop-App/);
    await expect(installDriveCredentials('/tmp/c.json')).rejects.toThrow(/Desktop-App/);
    await expect(connectDrive()).rejects.toThrow(/Desktop-App/);
    await expect(disconnectDrive()).rejects.toThrow(/Desktop-App/);
    await expect(listDriveFiles()).rejects.toThrow(/Desktop-App/);
    await expect(importDriveFiles(['id'])).rejects.toThrow(/Desktop-App/);
  });

  it('leitet Drive-Commands im Tauri-Modus korrekt weiter', async () => {
    const tauri = setupTauriMocks({
      dialogResult: '/tmp/credentials.json',
      onInvoke(cmd) {
        switch (cmd) {
          case 'drive_install_credentials':
          case 'drive_connect':
          case 'drive_disconnect':
            return {
              credentials_configured: true,
              credentials_path: '/tmp/credentials.json',
              credentials_error: null,
              connected: cmd !== 'drive_disconnect',
              token_expired: false,
            };
          case 'drive_list_files':
            return [];
          case 'drive_import_files':
            return { imported: [], errors: [] };
          default:
            return undefined;
        }
      },
    });

    expect(await pickDriveCredentialsFile()).toBe('/tmp/credentials.json');
    expect(openDialogMock).toHaveBeenCalledWith({
      multiple: false,
      directory: false,
      filters: [{ name: 'Google OAuth JSON', extensions: ['json'] }],
    });
    await installDriveCredentials('/tmp/credentials.json');
    await connectDrive();
    await listDriveFiles('  bericht ');
    await importDriveFiles(['id-1']);
    await disconnectDrive();

    expect(tauri.calls).toContainEqual({
      cmd: 'drive_install_credentials',
      args: { sourcePath: '/tmp/credentials.json' },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_list_files',
      args: { search: 'bericht' },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_import_files',
      args: { refs: ['id-1'] },
    });
  });
});
