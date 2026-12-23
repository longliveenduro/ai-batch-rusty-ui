import type { PDFDocumentProxy } from 'pdfjs-dist';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const { getDocumentMock, workerOptionsMock } = vi.hoisted(() => ({
  getDocumentMock: vi.fn(),
  workerOptionsMock: { workerSrc: '' },
}));

vi.mock('pdfjs-dist', () => ({
  GlobalWorkerOptions: workerOptionsMock,
  getDocument: getDocumentMock,
}));

vi.mock('pdfjs-dist/build/pdf.worker.min.mjs?url', () => ({
  default: 'blob:pdf-worker',
}));

import { openPdfDocument, renderPdfPage } from './pdfPreview';

describe('pdfPreview (pdfjs-dist v6 API)', () => {
  beforeEach(() => {
    getDocumentMock.mockReset();
    workerOptionsMock.workerSrc = '';
  });

  it('lädt den Worker und ruft getDocument ohne entferntes isEvalSupported auf', async () => {
    const fakeDoc = { numPages: 2 } as unknown as PDFDocumentProxy;
    getDocumentMock.mockReturnValue({ promise: Promise.resolve(fakeDoc) });

    const input = new Uint8Array([0x25, 0x50, 0x44, 0x46]);
    const doc = await openPdfDocument(input);

    expect(doc).toBe(fakeDoc);
    expect(workerOptionsMock.workerSrc).toBe('blob:pdf-worker');
    expect(getDocumentMock).toHaveBeenCalledTimes(1);

    const arg = getDocumentMock.mock.calls[0]?.[0] as Record<string, unknown>;
    expect(arg).toEqual({ data: expect.any(Uint8Array) });
    expect(Array.from(arg.data as Uint8Array)).toEqual(Array.from(input));
    expect(arg).not.toHaveProperty('isEvalSupported');
  });

  it('skaliert das Canvas und rendert mit canvas ohne veraltetes canvasContext', async () => {
    const viewport = { width: 500.2, height: 200.4 };
    const getViewport = vi.fn(({ scale }: { scale: number }) =>
      scale === 1 ? { width: 250, height: 100 } : viewport,
    );
    const render = vi.fn<(params: Record<string, unknown>) => { promise: Promise<void> }>(() => ({
      promise: Promise.resolve(),
    }));
    const doc = {
      getPage: vi.fn().mockResolvedValue({ getViewport, render }),
    } as unknown as PDFDocumentProxy;

    const canvas = document.createElement('canvas');
    vi.spyOn(canvas, 'getContext').mockReturnValue({} as CanvasRenderingContext2D);

    await renderPdfPage(doc, 1, canvas, 500);

    expect(getViewport).toHaveBeenNthCalledWith(1, { scale: 1 });
    expect(getViewport).toHaveBeenNthCalledWith(2, { scale: 2 });
    expect(canvas.width).toBe(501);
    expect(canvas.height).toBe(201);
    expect(render).toHaveBeenCalledWith({ canvas, viewport });
    expect(render.mock.calls[0]?.[0]).not.toHaveProperty('canvasContext');
  });

  it('wirft eine verständliche Fehlermeldung ohne Canvas-2D-Kontext', async () => {
    const doc = {
      getPage: vi.fn().mockResolvedValue({
        getViewport: vi.fn(() => ({ width: 300, height: 400 })),
        render: vi.fn(),
      }),
    } as unknown as PDFDocumentProxy;

    const canvas = document.createElement('canvas');
    vi.spyOn(canvas, 'getContext').mockReturnValue(null);

    await expect(renderPdfPage(doc, 1, canvas, 400)).rejects.toThrow(
      'Canvas-2D-Kontext ist nicht verfügbar.',
    );
  });
});
