import '@testing-library/jest-dom/vitest';
import { afterEach, vi } from 'vitest';
import { resetTauriMocks } from './tauriMock';

vi.mock('@tauri-apps/api/core', async () => {
  const { invokeMock } = await import('./tauriMock');
  return { invoke: invokeMock };
});

vi.mock('@tauri-apps/api/event', async () => {
  const { listenMock } = await import('./tauriMock');
  return { listen: listenMock };
});

vi.mock('@tauri-apps/plugin-dialog', async () => {
  const { openDialogMock, saveDialogMock } = await import('./tauriMock');
  return { open: openDialogMock, save: saveDialogMock };
});

vi.mock('@tauri-apps/plugin-notification', async () => {
  const {
    isPermissionGrantedMock,
    onNotificationActionMock,
    requestPermissionMock,
    sendNotificationMock,
  } = await import('./tauriMock');
  return {
    isPermissionGranted: isPermissionGrantedMock,
    requestPermission: requestPermissionMock,
    sendNotification: sendNotificationMock,
    onAction: onNotificationActionMock,
  };
});

afterEach(() => {
  resetTauriMocks();
  window.localStorage.clear();
});
