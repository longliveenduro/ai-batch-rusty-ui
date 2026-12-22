<script lang="ts">
  import { openArtifact, readArtifactPreview, saveArtifactAs, type RowFile } from './api';
  import {
    artifactDisplayName,
    artifactTypeLabel,
    classifyArtifact,
    createPreviewBlobUrl,
  } from './artifacts';
  import { formatSize } from './format';
  import { basenameOf } from './status';
  import PdfQuickView from './PdfQuickView.svelte';

  let {
    jobName,
    rowKey,
    file,
    isDemo,
  }: {
    jobName: string;
    rowKey: string;
    file: RowFile;
    isDemo: boolean;
  } = $props();

  let previewUrl = $state<string | null>(null);
  let previewError = $state<string | null>(null);
  let showPdfPreview = $state(false);
  let actionBusy = $state(false);
  let actionNotice = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);

  const displayName = $derived(artifactDisplayName(file));
  const kind = $derived(classifyArtifact(file));
  const typeLabel = $derived(artifactTypeLabel(file));
  const canAccessLocal = $derived(Boolean(file.path && !isDemo && jobName));

  function kindIcon(artifactKind: ReturnType<typeof classifyArtifact>): string {
    if (artifactKind === 'image') return '🖼️';
    if (artifactKind === 'pdf') return '📄';
    if (artifactKind === 'office') return '📑';
    return '📎';
  }

  async function loadImagePreview(
    name: string,
    key: string,
    id: string,
    isCancelled: () => boolean,
  ): Promise<string | null> {
    previewError = null;
    try {
      const dto = await readArtifactPreview(name, key, id);
      const url = createPreviewBlobUrl(dto.data_base64, dto.mime_type);
      if (isCancelled()) {
        URL.revokeObjectURL(url);
        return null;
      }
      previewUrl = url;
      return url;
    } catch (err) {
      if (!isCancelled()) {
        previewError = `Bildvorschau nicht möglich: ${String(err)}`;
      }
      return null;
    }
  }

  $effect(() => {
    const shouldLoad = canAccessLocal && kind === 'image';
    const name = jobName;
    const key = rowKey;
    const id = file.id;
    previewUrl = null;
    previewError = null;
    if (!shouldLoad) return;

    let cancelled = false;
    let activeUrl: string | null = null;
    void loadImagePreview(name, key, id, () => cancelled).then((url) => {
      activeUrl = url;
    });
    return () => {
      cancelled = true;
      if (activeUrl) URL.revokeObjectURL(activeUrl);
    };
  });

  $effect(() => {
    void file.id;
    showPdfPreview = false;
    actionNotice = null;
  });

  async function onOpenClick() {
    actionBusy = true;
    actionNotice = null;
    try {
      await openArtifact(jobName, rowKey, file.id);
    } catch (err) {
      actionNotice = { kind: 'err', text: String(err) };
    } finally {
      actionBusy = false;
    }
  }

  async function onSaveClick() {
    actionBusy = true;
    actionNotice = null;
    try {
      const saved = await saveArtifactAs(jobName, rowKey, file.id, displayName);
      if (saved) {
        actionNotice = { kind: 'ok', text: `Gespeichert: ${basenameOf(saved)}` };
      }
    } catch (err) {
      actionNotice = { kind: 'err', text: String(err) };
    } finally {
      actionBusy = false;
    }
  }
</script>

<div class="artifact-card" data-artifact-kind={kind}>
  <div class="artifact-header">
    <div class="artifact-meta">
      <span aria-hidden="true">{kindIcon(kind)}</span>
      <span class="artifact-name">{displayName}</span>
      <span class="badge">{typeLabel}</span>
      {#if file.size !== null}
        <span class="muted">({formatSize(file.size)})</span>
      {/if}
    </div>
    {#if canAccessLocal}
      <div class="row artifact-actions">
        {#if kind === 'pdf'}
          <button
            type="button"
            class="copy-btn"
            onclick={() => (showPdfPreview = !showPdfPreview)}
          >
            {showPdfPreview ? 'Vorschau schließen' : 'Schnellansicht'}
          </button>
        {/if}
        <button type="button" class="copy-btn" disabled={actionBusy} onclick={onOpenClick}>
          Öffnen
        </button>
        <button type="button" class="copy-btn" disabled={actionBusy} onclick={onSaveClick}>
          Speichern unter…
        </button>
      </div>
    {/if}
  </div>

  {#if file.error}
    <div class="notice warn artifact-notice">{file.error}</div>
  {/if}
  {#if previewUrl}
    <img class="artifact-image-preview" src={previewUrl} alt={displayName} />
  {:else if previewError}
    <div class="notice warn artifact-notice">{previewError}</div>
  {/if}
  {#if showPdfPreview && canAccessLocal}
    <PdfQuickView {jobName} {rowKey} fileId={file.id} fileName={displayName} />
  {/if}
  {#if actionNotice}
    <div class={['notice', actionNotice.kind, 'artifact-notice']}>{actionNotice.text}</div>
  {/if}
</div>
