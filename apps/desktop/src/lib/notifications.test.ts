import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  NOTIFICATION_STORAGE_KEY,
  buildJobFinishedNotification,
  defaultNotificationSettings,
  extractNotificationJobName,
  loadNotificationSettings,
  notifyJobFinished,
  onNotificationClick,
  saveNotificationSettings,
  sendTestNotification,
} from './notifications';
import {
  disableTauriRuntime,
  enableTauriRuntime,
  isPermissionGrantedMock,
  onNotificationActionMock,
  requestPermissionMock,
  resetTauriMocks,
  sendNotificationMock,
} from '../test/tauriMock';

describe('notifications – Persistenz', () => {
  beforeEach(() => {
    resetTauriMocks();
    window.localStorage.clear();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('liefert Defaults bei leerem localStorage und speichert gültige Werte', () => {
    expect(loadNotificationSettings()).toEqual({ enabled: true });
    saveNotificationSettings({ enabled: false });
    expect(window.localStorage.getItem(NOTIFICATION_STORAGE_KEY)).toBe('{"enabled":false}');
    expect(loadNotificationSettings()).toEqual({ enabled: false });
  });

  it('fällt bei defektem JSON oder falschem Typ robust auf Defaults zurück', () => {
    window.localStorage.setItem(NOTIFICATION_STORAGE_KEY, '{kaputt');
    expect(loadNotificationSettings()).toEqual(defaultNotificationSettings());

    window.localStorage.setItem(NOTIFICATION_STORAGE_KEY, 'null');
    expect(loadNotificationSettings()).toEqual(defaultNotificationSettings());

    window.localStorage.setItem(NOTIFICATION_STORAGE_KEY, '{"enabled":"ja"}');
    expect(loadNotificationSettings()).toEqual(defaultNotificationSettings());
  });

  it('fängt localStorage-Fehler in load/save ab', () => {
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('blocked');
    });
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('quota');
    });

    expect(loadNotificationSettings()).toEqual({ enabled: true });
    expect(() => saveNotificationSettings({ enabled: false })).not.toThrow();
  });
});

describe('notifications – Payload & Klick-Auswertung', () => {
  it('erzeugt deutsche Meldungen für alle 4 Endzustände sowie Batch und Hintergrund', () => {
    expect(
      buildJobFinishedNotification({
        kind: 'finished',
        name: 'batches/1',
        label: 'Monatsbericht',
        provider: 'gemini',
        mode: 'batch',
        status: 'succeeded',
      }),
    ).toEqual({
      title: 'Batch abgeschlossen',
      body: '„Monatsbericht“ ist fertig.',
      extra: { jobName: 'batches/1' },
    });

    expect(
      buildJobFinishedNotification({
        kind: 'finished',
        name: 'interactions/2',
        label: 'Long Decode',
        provider: 'gemini',
        mode: 'background',
        status: 'failed',
      }),
    ).toEqual({
      title: 'Hintergrund-Job fehlgeschlagen',
      body: '„Long Decode“ ist fehlgeschlagen.',
      extra: { jobName: 'interactions/2' },
    });

    expect(
      buildJobFinishedNotification({
        kind: 'finished',
        name: 'batches/3',
        label: ' ',
        provider: 'openai',
        mode: 'batch',
        status: 'cancelled',
      }),
    ).toEqual({
      title: 'Batch abgebrochen',
      body: '„batches/3“ wurde abgebrochen.',
      extra: { jobName: 'batches/3' },
    });

    expect(
      buildJobFinishedNotification({
        kind: 'finished',
        name: 'batches/4',
        label: 'Langläufer',
        provider: 'claude',
        mode: 'batch',
        status: 'expired',
      }),
    ).toEqual({
      title: 'Batch abgelaufen',
      body: '„Langläufer“ ist abgelaufen.',
      extra: { jobName: 'batches/4' },
    });
  });

  it('ignoriert Live-Chat und nicht-terminale Status', () => {
    expect(
      buildJobFinishedNotification({
        kind: 'finished',
        name: 'live/1',
        label: 'Chat',
        provider: 'claude',
        mode: 'live_chat',
        status: 'succeeded',
      }),
    ).toBeNull();

    expect(
      buildJobFinishedNotification({
        kind: 'finished',
        name: 'batches/run',
        label: 'Läuft noch',
        provider: 'gemini',
        mode: 'batch',
        status: 'running',
      }),
    ).toBeNull();
  });

  it('extrahiert jobName sicher aus onAction-Payloads', () => {
    expect(
      extractNotificationJobName({
        actionId: 'tap',
        notification: { extra: { jobName: '  batches/42  ' } },
      }),
    ).toBe('batches/42');
    expect(extractNotificationJobName({ notification: { extra: { jobName: '   ' } } })).toBeNull();
    expect(extractNotificationJobName({ notification: {} })).toBeNull();
    expect(extractNotificationJobName(null)).toBeNull();
  });
});

describe('notifications – Versand & Listener', () => {
  beforeEach(() => {
    resetTauriMocks();
  });

  it('blockiert Versand im Browser-Mock-Modus ohne Tauri-Runtime', async () => {
    disableTauriRuntime();
    const sent = await notifyJobFinished({
      kind: 'finished',
      name: 'batches/1',
      label: 'Test',
      provider: 'gemini',
      mode: 'batch',
      status: 'succeeded',
    });
    expect(sent).toBe(false);
    expect(sendNotificationMock).not.toHaveBeenCalled();

    expect(await sendTestNotification()).toEqual({
      kind: 'err',
      text: 'Desktop-Benachrichtigungen sind nur in der installierten Desktop-App verfügbar.',
    });
    const stop = await onNotificationClick(vi.fn());
    expect(() => stop()).not.toThrow();
    expect(onNotificationActionMock).not.toHaveBeenCalled();
  });

  it('prüft Berechtigung, fordert bei Bedarf an und fängt Fehler ab', async () => {
    enableTauriRuntime();
    const finished = {
      kind: 'finished' as const,
      name: 'batches/7',
      label: 'Analyse',
      provider: 'gemini' as const,
      mode: 'batch' as const,
      status: 'succeeded' as const,
    };

    isPermissionGrantedMock.mockResolvedValueOnce(false);
    requestPermissionMock.mockResolvedValueOnce('granted');
    expect(await notifyJobFinished(finished)).toBe(true);
    expect(requestPermissionMock).toHaveBeenCalledTimes(1);
    expect(sendNotificationMock).toHaveBeenCalledWith({
      title: 'Batch abgeschlossen',
      body: '„Analyse“ ist fertig.',
      extra: { jobName: 'batches/7' },
    });

    isPermissionGrantedMock.mockResolvedValueOnce(false);
    requestPermissionMock.mockResolvedValueOnce('denied');
    expect(await notifyJobFinished(finished)).toBe(false);
    expect(await sendTestNotification()).toEqual({
      kind: 'ok',
      text: 'Test-Benachrichtigung wurde an das System gesendet.',
    });

    isPermissionGrantedMock.mockResolvedValueOnce(false);
    requestPermissionMock.mockResolvedValueOnce('denied');
    expect(await sendTestNotification()).toEqual({
      kind: 'err',
      text: 'Benachrichtigungsberechtigung wurde vom System verweigert.',
    });

    sendNotificationMock.mockImplementationOnce(() => {
      throw new Error('D-Bus nicht erreichbar');
    });
    expect(await notifyJobFinished(finished)).toBe(false);

    sendNotificationMock.mockImplementationOnce(() => {
      throw new Error('D-Bus offline');
    });
    expect(await sendTestNotification()).toEqual({
      kind: 'err',
      text: 'Test-Benachrichtigung fehlgeschlagen: D-Bus offline',
    });
  });

  it('registriert onNotificationClick und räumt per unregister auf', async () => {
    enableTauriRuntime();
    const unregister = vi.fn().mockResolvedValue(undefined);
    let captured: ((action: unknown) => void) | null = null;
    onNotificationActionMock.mockImplementationOnce(async (cb) => {
      captured = cb;
      return { unregister };
    });

    const onClick = vi.fn();
    const stop = await onNotificationClick(onClick);
    captured!({ actionId: 'tap', notification: { extra: { jobName: 'batches/click-1' } } });
    captured!({ actionId: 'tap', notification: {} });
    expect(onClick).toHaveBeenNthCalledWith(1, 'batches/click-1');
    expect(onClick).toHaveBeenNthCalledWith(2, null);

    stop();
    expect(unregister).toHaveBeenCalledTimes(1);

    onNotificationActionMock.mockRejectedValueOnce(new Error('ACL denied'));
    const fallbackStop = await onNotificationClick(onClick);
    expect(() => fallbackStop()).not.toThrow();
  });
});
