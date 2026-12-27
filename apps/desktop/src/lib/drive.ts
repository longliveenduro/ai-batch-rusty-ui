import { invoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from './api';

export type DriveItemKind = 'pdf' | 'google_doc' | 'google_slides' | 'google_sheets' | 'other';

export interface DriveStatus {
  credentials_configured: boolean;
  credentials_path: string;
  credentials_error: string | null;
  connected: boolean;
  token_expired: boolean;
}

export interface DriveFileItem {
  id: string;
  name: string;
  mime_type: string;
  kind: DriveItemKind;
  modified_time: string | null;
  size: number | null;
  will_export_as_pdf: boolean;
}

export interface DriveImportResult {
  file_id: string;
  name: string;
  local_path: string;
  mime_type: string;
  exported_as_pdf: boolean;
  size: number;
}

export interface DriveImportBatchResult {
  imported: DriveImportResult[];
  errors: string[];
}

const DRIVE_DESKTOP_ONLY_MSG = 'Google Drive ist nur in der installierten Desktop-App verfügbar.';

const MOCK_DRIVE_STATUS: DriveStatus = {
  credentials_configured: false,
  credentials_path: '~/.config/ai-batch-rusty-ui/credentials.json',
  credentials_error: null,
  connected: false,
  token_expired: false,
};

const KIND_LABELS: Record<DriveItemKind, string> = {
  pdf: 'PDF',
  google_doc: 'Google Doc',
  google_slides: 'Google Slides',
  google_sheets: 'Google Sheets',
  other: 'Datei',
};

export function driveKindLabel(kind: DriveItemKind): string {
  return KIND_LABELS[kind];
}

export function shortDriveId(id: string): string {
  return id.slice(0, 6);
}

export function parseDriveLinkLines(raw: string): string[] {
  return raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

export function collectDriveRefs(selectedIds: string[], linksText: string): string[] {
  return [...new Set([...selectedIds, ...parseDriveLinkLines(linksText)])];
}

export function formatDriveDate(iso: string | null): string {
  if (!iso) return '';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toLocaleString('de-DE', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function isDriveReady(status: DriveStatus | null): boolean {
  return Boolean(status?.credentials_configured && status.connected && !status.token_expired);
}

export function driveConnectLabel(status: DriveStatus | null, reconnectHint: boolean): string {
  if (status?.token_expired || reconnectHint) return 'Im Browser neu anmelden';
  return 'Mit Google Drive verbinden';
}

export async function getDriveStatus(): Promise<DriveStatus> {
  if (isTauriRuntime()) return invoke<DriveStatus>('drive_status');
  return MOCK_DRIVE_STATUS;
}

export async function pickDriveCredentialsFile(): Promise<string | null> {
  if (!isTauriRuntime()) {
    throw new Error(DRIVE_DESKTOP_ONLY_MSG);
  }
  const { open } = await import('@tauri-apps/plugin-dialog');
  const selected = await open({
    multiple: false,
    directory: false,
    filters: [{ name: 'Google OAuth JSON', extensions: ['json'] }],
  });
  if (!selected) return null;
  return Array.isArray(selected) ? (selected[0] ?? null) : selected;
}

async function invokeDrive<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (!isTauriRuntime()) {
    throw new Error(DRIVE_DESKTOP_ONLY_MSG);
  }
  return invoke<T>(cmd, args);
}

export async function installDriveCredentials(sourcePath: string): Promise<DriveStatus> {
  return invokeDrive<DriveStatus>('drive_install_credentials', { sourcePath });
}

export async function connectDrive(): Promise<DriveStatus> {
  return invokeDrive<DriveStatus>('drive_connect');
}

export async function disconnectDrive(): Promise<DriveStatus> {
  return invokeDrive<DriveStatus>('drive_disconnect');
}

export async function listDriveFiles(search?: string): Promise<DriveFileItem[]> {
  const trimmed = search?.trim();
  return invokeDrive<DriveFileItem[]>('drive_list_files', { search: trimmed ? trimmed : null });
}

export async function importDriveFiles(refs: string[]): Promise<DriveImportBatchResult> {
  return invokeDrive<DriveImportBatchResult>('drive_import_files', { refs });
}
