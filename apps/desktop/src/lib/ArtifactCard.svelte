<script lang="ts">
  import {
    openArtifact,
    readArtifactPreview,
    retryArtifactDownload,
    saveArtifactAs,
    type RowFile,
  } from './api';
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
    canRetryDownload = false,
    onFileUpdated,
  }: {
    jobName: string;
    rowKey: string;
    file: RowFile;
    isDemo: boolean;
    canRetryDownload?: boolean;
    onFileUpdated?: (updated: RowFile) => void;
  } = $props();

  let retryOverride = $state<{ scope: string; file: RowFile } | null>(null);
  let retrying = $state(false);
  let previewUrl = $state<string | null>(null);
  let previewError = $state<string | null>(null);
  let showPdfPreview = $state(false);
  let actionBusy = $state(false);
  let actionNotice = $state<{ kind: 'ok' | 'err'; text: string } | null>(null);

  const cardScope = $derived(`${jobName}\0${rowKey}\0${file.id}`);
  const activeFile = $derived(
    retryOverride && retryOverride.scope === cardScope ? retryOverride.file : file,
  );
  const displayName = $derived(artifactDisplayName(activeFile));
  const kind = $derived(classifyArtifact(activeFile));
  const typeLabel = $derived(artifactTypeLabel(activeFile));
  const canAccessLocal = $derived(Boolean(activeFile.path && !isDemo && jobName));
  const showRetryButton = $derived(
    Boolean(canRetryDownload && !isDemo && jobName && !activeFile.path && activeFile.error),
  );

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
    const id = activeFile.id;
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
    void file;
    retryOverride = null;
  });

  $effect(() => {
    void cardScope;
    showPdfPreview = false;
    actionNotice = null;
    retrying = false;
  });

  function applyRetryResult(scope: string, updated: RowFile) {
    if (cardScope !== scope) return;
    retryOverride = { scope, file: updated };
    onFileUpdated?.(updated);
  }

  async function onRetryClick() {
    const scope = cardScope;
    retrying = true;
    actionNotice = null;
    try {
      const updated = await retryArtifactDownload(jobName, rowKey, activeFile.id);
      applyRetryResult(scope, updated);
    } catch (err) {
      if (cardScope === scope) actionNotice = { kind: 'err', text: String(err) };
    } finally {
      if (cardScope === scope) retrying = false;
    }
  }

  async function onOpenClick() {
    actionBusy = true;
    actionNotice = null;
    try {
      await openArtifact(jobName, rowKey, activeFile.id);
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
      const saved = await saveArtifactAs(jobName, rowKey, activeFile.id, displayName);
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
      {#if activeFile.size !== null}
        <span class="muted">({formatSize(activeFile.size)})</span>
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
    {:else if showRetryButton}
      <div class="row artifact-actions">
        <button
          type="button"
          class="copy-btn"
          disabled={retrying}
          aria-busy={retrying}
          onclick={onRetryClick}
        >
          {retrying ? 'Lädt herunter …' : 'Erneut herunterladen'}
        </button>
      </div>
    {/if}
  </div>

  {#if activeFile.error}
    <div class="notice warn artifact-notice">{activeFile.error}</div>
  {/if}
  {#if previewUrl}
    <img class="artifact-image-preview" src={previewUrl} alt={displayName} />
  {:else if previewError}
    <div class="notice warn artifact-notice">{previewError}</div>
  {/if}
  {#if showPdfPreview && canAccessLocal}
    <PdfQuickView {jobName} {rowKey} fileId={activeFile.id} fileName={displayName} />
  {/if}
  {#if actionNotice}
    <div class={['notice', actionNotice.kind, 'artifact-notice']}>{actionNotice.text}</div>
  {/if}
</div>
