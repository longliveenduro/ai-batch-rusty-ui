import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { RowFile } from './api';
import ArtifactCard from './ArtifactCard.svelte';
import { createPreviewBlobUrl } from './artifacts';
import * as pdfPreviewMod from './pdfPreview';
import { saveDialogMock, setupTauriMocks } from '../test/tauriMock';

vi.mock('./pdfPreview', () => ({
  openPdfDocument: vi.fn(),
  renderPdfPage: vi.fn(),
}));

const openPdfMock = vi.mocked(pdfPreviewMod.openPdfDocument);
const renderPdfPageMock = vi.mocked(pdfPreviewMod.renderPdfPage);

describe('ArtifactCard', () => {
  const createObjectUrlSpy = vi.fn<(obj: Blob | MediaSource) => string>(() => 'blob:mock-preview');
  const revokeObjectUrlSpy = vi.fn<(url: string) => void>();

  beforeEach(() => {
    openPdfMock.mockReset();
    renderPdfPageMock.mockReset();
    createObjectUrlSpy.mockReset();
    createObjectUrlSpy.mockReturnValue('blob:mock-preview');
    revokeObjectUrlSpy.mockReset();
    Object.defineProperty(URL, 'createObjectURL', {
      configurable: true,
      value: createObjectUrlSpy,
    });
    Object.defineProperty(URL, 'revokeObjectURL', {
      configurable: true,
      value: revokeObjectUrlSpy,
    });
  });

  it('lädt Bildvorschauen inline und gibt Blob-URLs beim Unmount wieder frei', async () => {
    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'read_artifact_preview') {
          return {
            name: 'diagramm.png',
            kind: 'image',
            mime_type: 'image/png',
            size: 3,
            data_base64: btoa('PNG'),
          };
        }
        return undefined;
      },
    });
    const file: RowFile = {
      id: 'img-1',
      name: 'diagramm.png',
      path: 'artifacts/j/prompt-1/img-1/diagramm.png',
      size: 1536,
      error: null,
    };

    const { unmount } = render(ArtifactCard, {
      jobName: 'batches/j',
      rowKey: 'prompt-1',
      file,
      isDemo: false,
    });

    const img = await screen.findByRole('img', { name: 'diagramm.png' });
    expect(img).toHaveAttribute('src', 'blob:mock-preview');
    expect(tauri.calls).toContainEqual({
      cmd: 'read_artifact_preview',
      args: { jobName: 'batches/j', rowKey: 'prompt-1', fileId: 'img-1' },
    });

    unmount();
    expect(revokeObjectUrlSpy).toHaveBeenCalledWith('blob:mock-preview');
  });

  it('bereinigt SVG-Vorschauen vor dem Erzeugen der Blob-URL', async () => {
    const dirtySvg = btoa('<svg><script>alert(1)</script><text>Vektor</text></svg>');
    createPreviewBlobUrl(dirtySvg, 'image/svg+xml');
    const blobArg = createObjectUrlSpy.mock.calls[0]?.[0] as unknown as Blob;
    expect(blobArg).toBeInstanceOf(Blob);
    expect(blobArg.type).toBe('image/svg+xml');
    const text = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result ?? ''));
      reader.onerror = () => reject(reader.error);
      reader.readAsText(blobArg);
    });
    expect(text).not.toContain('<script');
    expect(text).toContain('Vektor');
  });

  it('zeigt Fallback-Warnung bei fehlgeschlagener Bildvorschau, Aktionen bleiben nutzbar', async () => {
    setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'read_artifact_preview') throw new Error('Datei beschädigt');
        return undefined;
      },
    });
    render(ArtifactCard, {
      jobName: 'batches/j',
      rowKey: 'prompt-1',
      file: {
        id: 'img-bad',
        name: 'defekt.jpg',
        path: 'artifacts/j/prompt-1/img-bad/defekt.jpg',
        size: 100,
        error: null,
      },
      isDemo: false,
    });

    expect(await screen.findByText(/Bildvorschau nicht möglich:.*Datei beschädigt/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Öffnen' })).toBeEnabled();
    expect(screen.getByRole('button', { name: 'Speichern unter…' })).toBeEnabled();
  });

  it('lädt PDF-Schnellansicht erst auf Klick und erlaubt Seitenwechsel und Schließen', async () => {
    const user = userEvent.setup();
    const destroyMock = vi.fn().mockResolvedValue(undefined);
    openPdfMock.mockResolvedValue({ numPages: 3, loadingTask: { destroy: destroyMock } } as never);
    renderPdfPageMock.mockResolvedValue(undefined);

    const tauri = setupTauriMocks({
      onInvoke(cmd) {
        if (cmd === 'read_artifact_preview') {
          return {
            name: 'bericht.pdf',
            kind: 'pdf',
            mime_type: 'application/pdf',
            size: 8,
            data_base64: btoa('%PDF-1.7'),
          };
        }
        return undefined;
      },
    });

    render(ArtifactCard, {
      jobName: 'batches/j',
      rowKey: 'prompt-1',
      file: {
        id: 'pdf-1',
        name: 'bericht.pdf',
        path: 'artifacts/j/prompt-1/pdf-1/bericht.pdf',
        size: 2048,
        error: null,
      },
      isDemo: false,
    });

    // Vor Klick noch kein Lazy-Load!
    expect(tauri.calls.some((c) => c.cmd === 'read_artifact_preview')).toBe(false);

    await user.click(screen.getByRole('button', { name: 'Schnellansicht' }));
    expect(await screen.findByText('Seite 1 / 3')).toBeInTheDocument();
    await waitFor(() => expect(renderPdfPageMock).toHaveBeenCalledTimes(1));

    await user.click(screen.getByRole('button', { name: 'Weiter →' }));
    expect(await screen.findByText('Seite 2 / 3')).toBeInTheDocument();
    await waitFor(() => expect(renderPdfPageMock).toHaveBeenCalledTimes(2));

    await user.click(screen.getByRole('button', { name: '← Zurück' }));
    expect(await screen.findByText('Seite 1 / 3')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Vorschau schließen' }));
    expect(screen.queryByText('Seite 1 / 3')).not.toBeInTheDocument();
    expect(destroyMock).toHaveBeenCalled();
  });

  it('unterstützt Öffnen, Speichern unter…, Abbruch und Fehler bei Office-Dateien', async () => {
    const user = userEvent.setup();
    let failOpen = false;
    const tauri = setupTauriMocks({
      saveDialogResult: '/tmp/auswertung.xlsx',
      onInvoke(cmd) {
        if (cmd === 'open_artifact') {
          if (failOpen) throw new Error('xdg-open fehlgeschlagen');
          return null;
        }
        if (cmd === 'save_artifact_as') return 512;
        return undefined;
      },
    });

    render(ArtifactCard, {
      jobName: 'batches/j',
      rowKey: 'prompt-1',
      file: {
        id: 'off-1',
        name: 'auswertung.xlsx',
        path: 'artifacts/j/prompt-1/off-1/auswertung.xlsx',
        size: 512,
        error: null,
      },
      isDemo: false,
    });

    expect(screen.getByText('Excel')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Öffnen' }));
    expect(tauri.calls).toContainEqual({
      cmd: 'open_artifact',
      args: { jobName: 'batches/j', rowKey: 'prompt-1', fileId: 'off-1' },
    });

    await user.click(screen.getByRole('button', { name: 'Speichern unter…' }));
    expect(saveDialogMock).toHaveBeenCalledWith({ defaultPath: 'auswertung.xlsx' });
    expect(await screen.findByText('Gespeichert: auswertung.xlsx')).toBeInTheDocument();

    // Dialog-Abbruch löst kein invoke aus
    const saveCallsBefore = tauri.calls.filter((c) => c.cmd === 'save_artifact_as').length;
    tauri.setSaveDialogResult(null);
    await user.click(screen.getByRole('button', { name: 'Speichern unter…' }));
    expect(tauri.calls.filter((c) => c.cmd === 'save_artifact_as')).toHaveLength(saveCallsBefore);

    // Fehler beim Öffnen wird angezeigt
    failOpen = true;
    await user.click(screen.getByRole('button', { name: 'Öffnen' }));
    expect(await screen.findByText(/xdg-open fehlgeschlagen/)).toBeInTheDocument();
  });

  it('blendet Aktionen ohne lokalen Pfad / im Demo-Modus aus und zeigt Dateifehler', () => {
    render(ArtifactCard, {
      jobName: 'demo/1',
      rowKey: 'prompt-1',
      file: {
        id: 'err-1',
        name: 'kaputt.docx',
        path: null,
        size: null,
        error: 'Download abgebrochen',
      },
      isDemo: false,
    });

    expect(screen.getByText('Word')).toBeInTheDocument();
    expect(screen.getByText('Download abgebrochen')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Öffnen' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Speichern unter…' })).not.toBeInTheDocument();
  });
});
