import { describe, expect, it } from 'vitest';
import {
  collectDriveRefs,
  connectDrive,
  disconnectDrive,
  discoverDriveCredentials,
  driveConnectLabel,
  driveCredentialsBadge,
  driveCredentialsDetail,
  driveKindLabel,
  driveRemoveCredentialsLabel,
  driveWizardToggleLabel,
  formatCandidateDate,
  formatDriveDate,
  getDriveStatus,
  importDriveFiles,
  installDriveCredentials,
  installDriveCredentialsJson,
  installDriveCredentialsPair,
  isDriveReady,
  listDriveFiles,
  openDriveSetupPage,
  pickDriveCredentialsFile,
  removeDriveCredentials,
  shortDriveId,
  type DriveStatus,
} from './drive';
import { disableTauriRuntime, openDialogMock, setupTauriMocks } from '../test/tauriMock';

function makeStatus(overrides: Partial<DriveStatus> = {}): DriveStatus {
  return {
    credentials_configured: false,
    credentials_source: 'none',
    embedded_credentials_available: false,
    custom_credentials_present: false,
    credentials_path: '/home/test/.config/ai-batch-rusty-ui/credentials.json',
    credentials_error: null,
    connected: false,
    token_expired: false,
    ...overrides,
  };
}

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
    expect(formatCandidateDate(null)).toBe('');
    expect(formatCandidateDate(1_798_367_400)).toContain('2026');
    expect(
      collectDriveRefs(['id-1', 'id-2'], ' id-2 \n\n https://drive.google.com/file/d/id-3/view '),
    ).toEqual(['id-1', 'id-2', 'https://drive.google.com/file/d/id-3/view']);
    expect(
      isDriveReady(makeStatus({ credentials_configured: true, connected: true, token_expired: false })),
    ).toBe(true);
    expect(
      driveConnectLabel(
        makeStatus({ credentials_configured: true, connected: true, token_expired: true }),
        false,
      ),
    ).toBe('Im Browser neu anmelden');
    expect(driveConnectLabel(null, true)).toBe('Im Browser neu anmelden');
    expect(driveConnectLabel(null, false)).toBe('Mit Google Drive verbinden');
  });

  it('liefert konsistente Badges, Details und Beschriftungen je Credential-Quelle', () => {
    const none = makeStatus();
    expect(driveCredentialsBadge(none)).toEqual({ label: 'fehlt', tone: 'warn' });
    expect(driveCredentialsDetail(none)).toBe(none.credentials_path);
    expect(driveRemoveCredentialsLabel(none)).toBe('Eigene credentials.json entfernen');

    const embedded = makeStatus({
      credentials_configured: true,
      credentials_source: 'embedded',
      embedded_credentials_available: true,
    });
    expect(driveCredentialsBadge(embedded)).toEqual({ label: 'integriert', tone: 'ok' });
    expect(driveCredentialsDetail(embedded)).toContain('Eingebauter App-Client');
    expect(driveRemoveCredentialsLabel(embedded)).toBe('Auf integrierten Client zurücksetzen');
    expect(driveWizardToggleLabel(embedded)).toBe('Eigene Credentials nutzen…');

    const file = makeStatus({
      credentials_configured: true,
      credentials_source: 'file',
      custom_credentials_present: true,
    });
    expect(driveCredentialsBadge(file)).toEqual({ label: 'eigene Datei', tone: 'ok' });
    expect(driveWizardToggleLabel(file)).toBe('Credentials ändern…');

    const invalid = makeStatus({
      custom_credentials_present: true,
      credentials_error: 'Kaputte JSON-Datei',
    });
    expect(driveCredentialsBadge(invalid)).toEqual({ label: 'ungültig', tone: 'err' });
  });

  it('liefert im Browser-Mock sicheren Status und Desktop-only-Fehler', async () => {
    disableTauriRuntime();
    const status = await getDriveStatus();
    expect(status.credentials_configured).toBe(false);
    expect(status.credentials_source).toBe('none');
    await expect(pickDriveCredentialsFile()).rejects.toThrow(/Desktop-App/);
    await expect(installDriveCredentials('/tmp/c.json')).rejects.toThrow(/Desktop-App/);
    await expect(installDriveCredentialsJson('{}')).rejects.toThrow(/Desktop-App/);
    await expect(installDriveCredentialsPair('cid', 'sec')).rejects.toThrow(/Desktop-App/);
    await expect(removeDriveCredentials()).rejects.toThrow(/Desktop-App/);
    await expect(discoverDriveCredentials()).rejects.toThrow(/Desktop-App/);
    await expect(openDriveSetupPage('enable_drive_api')).rejects.toThrow(/Desktop-App/);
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
          case 'drive_install_credentials_json':
          case 'drive_install_credentials_pair':
          case 'drive_remove_credentials':
          case 'drive_connect':
          case 'drive_disconnect':
            return makeStatus({
              credentials_configured: cmd !== 'drive_remove_credentials',
              credentials_source: cmd === 'drive_remove_credentials' ? 'none' : 'file',
              custom_credentials_present: cmd !== 'drive_remove_credentials',
              connected: cmd === 'drive_connect',
            });
          case 'drive_discover_credentials':
            return [];
          case 'drive_open_setup_page':
            return null;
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
    await installDriveCredentialsJson('{"installed":{}}');
    await installDriveCredentialsPair('cid', 'sec', '  my-proj  ');
    await installDriveCredentialsPair('cid', 'sec', '   ');
    await discoverDriveCredentials();
    await openDriveSetupPage('auth_platform_clients');
    await removeDriveCredentials();
    await connectDrive();
    await listDriveFiles('  bericht ');
    await importDriveFiles(['id-1']);
    await disconnectDrive();

    expect(tauri.calls).toContainEqual({
      cmd: 'drive_install_credentials_json',
      args: { rawJson: '{"installed":{}}' },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_install_credentials_pair',
      args: { clientId: 'cid', clientSecret: 'sec', projectId: 'my-proj' },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_install_credentials_pair',
      args: { clientId: 'cid', clientSecret: 'sec', projectId: null },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_open_setup_page',
      args: { page: 'auth_platform_clients' },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'drive_remove_credentials',
      args: undefined,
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
