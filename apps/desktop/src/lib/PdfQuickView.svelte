<script lang="ts">
  import type { PDFDocumentProxy } from 'pdfjs-dist';
  import { readArtifactPreview } from './api';
  import { base64ToBytes } from './artifacts';
  import { openPdfDocument, renderPdfPage } from './pdfPreview';

  let {
    jobName,
    rowKey,
    fileId,
    fileName,
  }: {
    jobName: string;
    rowKey: string;
    fileId: string;
    fileName: string;
  } = $props();

  let canvasEl: HTMLCanvasElement | null = $state(null);
  let frameEl: HTMLDivElement | null = $state(null);
  let pdfDoc = $state.raw<PDFDocumentProxy | null>(null);
  let pageNumber = $state(1);
  let pageCount = $state(0);
  let loading = $state(true);
  let errorMessage = $state<string | null>(null);

  async function loadDocument(
    name: string,
    key: string,
    id: string,
    isCancelled: () => boolean,
  ): Promise<PDFDocumentProxy | null> {
    loading = true;
    errorMessage = null;
    pageNumber = 1;
    pageCount = 0;
    try {
      const preview = await readArtifactPreview(name, key, id);
      const doc = await openPdfDocument(base64ToBytes(preview.data_base64));
      if (isCancelled()) {
        void doc.loadingTask.destroy();
        return null;
      }
      pdfDoc = doc;
      pageCount = doc.numPages;
      return doc;
    } catch (err) {
      if (!isCancelled()) {
        errorMessage = `PDF-Vorschau fehlgeschlagen: ${String(err)}`;
      }
      return null;
    } finally {
      if (!isCancelled()) loading = false;
    }
  }

  $effect(() => {
    const name = jobName;
    const key = rowKey;
    const id = fileId;
    let cancelled = false;
    let loaded: PDFDocumentProxy | null = null;
    void loadDocument(name, key, id, () => cancelled).then((doc) => {
      loaded = doc;
    });
    return () => {
      cancelled = true;
      pdfDoc = null;
      if (loaded) void loaded.loadingTask.destroy();
    };
  });

  $effect(() => {
    const doc = pdfDoc;
    const canvas = canvasEl;
    const page = pageNumber;
    const width = frameEl?.clientWidth ?? 640;
    if (!doc || !canvas || page < 1) return;
    let cancelled = false;
    renderPdfPage(doc, page, canvas, width).catch((err) => {
      if (!cancelled) {
        errorMessage = `PDF-Seite ${page} konnte nicht gerendert werden: ${String(err)}`;
      }
    });
    return () => {
      cancelled = true;
    };
  });

  function stepPage(delta: number) {
    const next = pageNumber + delta;
    if (next >= 1 && next <= pageCount) {
      pageNumber = next;
    }
  }
</script>

<div class="pdf-quick-view" bind:this={frameEl}>
  <div class="pdf-toolbar">
    <span class="muted">{fileName}</span>
    {#if pageCount > 0}
      <div class="row">
        <button
          type="button"
          class="copy-btn"
          disabled={pageNumber <= 1}
          onclick={() => stepPage(-1)}
        >
          ← Zurück
        </button>
        <span class="muted">Seite {pageNumber} / {pageCount}</span>
        <button
          type="button"
          class="copy-btn"
          disabled={pageNumber >= pageCount}
          onclick={() => stepPage(1)}
        >
          Weiter →
        </button>
      </div>
    {/if}
  </div>
  {#if loading}
    <p class="muted" style="margin: 8px 0 0;">PDF wird geladen …</p>
  {:else if errorMessage}
    <div class="notice warn" style="margin-top: 8px;">{errorMessage}</div>
  {:else}
    <div class="pdf-canvas-wrap">
      <canvas bind:this={canvasEl} aria-label={`PDF-Vorschau ${fileName}, Seite ${pageNumber}`}></canvas>
    </div>
  {/if}
</div>
