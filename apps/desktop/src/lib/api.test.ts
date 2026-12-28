import { describe, expect, it } from 'vitest';
import {
  APP_VERSION,
  activeFilesHint,
  cancelJob,
  continueJobConversation,
  deleteApiKey,
  deleteJob,
  exportJobMarkdown,
  generateJobLabel,
  getApiKeyStatuses,
  getAppInfo,
  getModelPricing,
  importLegacyJobs,
  isClaudeContainerUploadFile,
  listJobs,
  listModels,
  listProviders,
  onJobEvent,
  openArtifact,
  pickFiles,
  pollJobNow,
  readArtifactPreview,
  reuseJobInputs,
  saveArtifactAs,
  setApiKey,
  startJob,
  updateJobDetails,
  validateFiles,
  type JobEvent,
  type StartJobRequest,
} from './api';
import {
  disableTauriRuntime,
  enableTauriRuntime,
  invokeMock,
  makeJobEntry,
  makeReusedInputs,
  openDialogMock,
  saveDialogMock,
  setupTauriMocks,
} from '../test/tauriMock';

const SAMPLE_START_REQUEST: StartJobRequest = {
  provider: 'gemini',
  mode: 'batch',
  model: 'gemini-4-carbon',
  label: 'Test',
  file_paths: ['/tmp/a.pdf'],
  system: 'System',
  prompts_text: 'Frage',
  think: 'medium',
  max_out: 32768,
  cache: false,
  code: false,
  auto_name: true,
  name_model: 'gemini-3.5-flash-lite',
  name_think: 'medium',
};

describe('api – Browser-Mock-Fallbacks', () => {
  it('liefert konsistente Vorschau-Daten ohne Tauri-Runtime', async () => {
    disableTauriRuntime();

    const info = await getAppInfo();
    expect(info.runtime_mode).toBe('browser_mock');
    expect(info.version).toBe(APP_VERSION);
    expect(info.version).toMatch(
      /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/,
    );
    expect(info.default_name_model).toBe('gemini-3.5-flash-lite');

    const providers = await listProviders();
    expect(providers.map((p) => [p.provider, p.batch_ready])).toEqual([
      ['gemini', true],
      ['openai', false],
      ['claude', false],
    ]);

    const geminiModels = await listModels('gemini');
    expect(geminiModels.some((m) => m.best)).toBe(true);
    expect(geminiModels.find((m) => m.name === 'gemini-4-carbon')?.default_effort).toBe('high');
    expect(
      geminiModels
        .filter((m) => m.name !== 'gemini-4-carbon')
        .every((m) => m.default_effort === null),
    ).toBe(true);
    expect((await listModels('openai')).every((m) => m.default_effort === null)).toBe(true);
    expect((await listModels('claude')).every((m) => m.default_effort === null)).toBe(true);
    expect((await getModelPricing('gemini', 'gemini-4-carbon'))?.rows).toHaveLength(2);
    expect((await getModelPricing('openai', 'gpt-6.3-astra'))?.rows).toHaveLength(1);
    expect((await getModelPricing('claude', 'claude-fable-5-2'))?.rows).toHaveLength(1);

    expect(await listJobs('test')).toEqual([]);
    const keys = await getApiKeyStatuses();
    expect(keys).toHaveLength(3);
    expect(keys.every((k) => !k.configured && k.source === null)).toBe(true);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('validiert Dateitypen im Browser-Mock anbieterspezifisch', async () => {
    disableTauriRuntime();

    expect(await validateFiles('gemini', ['bericht.pdf', 'ton.mp3', 'folie.pptx'])).toEqual([]);
    expect(await validateFiles('gemini', ['README'])).toEqual([
      expect.stringContaining('Ohne Endung'),
    ]);
    expect(await validateFiles('claude', ['angebot.docx', 'tabelle.xlsx', 'deck.pptx'])).toHaveLength(
      3,
    );
    expect(
      await validateFiles(
        'claude',
        ['daten.csv', 'angebot.docx', 'tabelle.xlsx', 'alt.xls', 'deck.pptx', 'alt.doc', 'alt.odt'],
        true,
      ),
    ).toHaveLength(2);
    expect(isClaudeContainerUploadFile('/tmp/umsatz.XLSX')).toBe(true);
    expect(isClaudeContainerUploadFile('/tmp/daten.csv')).toBe(true);
    expect(isClaudeContainerUploadFile('/tmp/bericht.pdf')).toBe(false);
    expect(isClaudeContainerUploadFile('/tmp/v1.0/README')).toBe(false);
    const providers = await listProviders();
    const claudeSpec = providers.find((p) => p.provider === 'claude')!;
    expect(activeFilesHint(claudeSpec, false)).toBe(claudeSpec.files_hint);
    expect(activeFilesHint(claudeSpec, true)).toContain('.xlsx');
    expect(activeFilesHint(null, true)).toBe('');
    expect(await validateFiles('openai', ['podcast.mp3', 'clip.mp4', 'bild.png'])).toHaveLength(2);
  });

  it('wirft verständliche Fehler für Desktop-only-Aktionen und liefert Noop-Unlisten', async () => {
    disableTauriRuntime();

    await expect(setApiKey('gemini', 'key')).rejects.toThrow(/Desktop-App/);
    await expect(deleteApiKey('gemini')).rejects.toThrow(/Desktop-App/);
    await expect(importLegacyJobs('/tmp/batch_jobs.json')).rejects.toThrow(/Desktop-App/);
    await expect(startJob(SAMPLE_START_REQUEST)).rejects.toThrow(/Desktop-App/);
    await expect(cancelJob('batches/1')).rejects.toThrow(/Desktop-App/);
    await expect(deleteJob('batches/1')).rejects.toThrow(/Desktop-App/);
    await expect(pollJobNow('batches/1')).rejects.toThrow(/Desktop-App/);
    await expect(reuseJobInputs('batches/1')).rejects.toThrow(/Desktop-App/);
    await expect(continueJobConversation('batches/1', 'prompt-1')).rejects.toThrow(/Desktop-App/);
    await expect(updateJobDetails('batches/1', 'Neu', 'Desc')).rejects.toThrow(/Desktop-App/);
    await expect(generateJobLabel('batches/1', 'm', 'low')).rejects.toThrow(/Desktop-App/);
    await expect(pickFiles()).rejects.toThrow(/Desktop-App/);
    await expect(readArtifactPreview('batches/1', 'prompt-1', 'f1')).rejects.toThrow(/Desktop-App/);
    await expect(openArtifact('batches/1', 'prompt-1', 'f1')).rejects.toThrow(/Desktop-App/);
    await expect(saveArtifactAs('batches/1', 'prompt-1', 'f1', 'a.pdf')).rejects.toThrow(
      /Desktop-App/,
    );
    await expect(exportJobMarkdown('batches/1', 'bericht')).rejects.toThrow(/Desktop-App/);

    const unlisten = await onJobEvent(() => {});
    expect(() => unlisten()).not.toThrow();
  });
});

describe('api – Tauri-IPC-Modus', () => {
  it('leitet Befehle mit erwarteten Parametern an invoke weiter', async () => {
    const job = makeJobEntry({ name: 'batches/abc' });
    const reused = makeReusedInputs();
    const tauri = setupTauriMocks({
      jobs: [job],
      onInvoke(cmd) {
        switch (cmd) {
          case 'start_job':
            return 'lokal/123';
          case 'cancel_job':
            return null;
          case 'delete_job':
            return true;
          case 'poll_job_now':
            return null;
          case 'reuse_job_inputs':
            return reused;
          case 'continue_job_conversation':
            return reused;
          case 'set_api_key':
            return null;
          case 'delete_api_key':
            return null;
          case 'import_legacy_jobs':
            return { imported: 1, updated: 0, total: 1 };
          case 'update_job_details':
            return job;
          case 'generate_job_label':
            return job;
          default:
            return undefined;
        }
      },
    });

    await getAppInfo();
    await listProviders();
    await listModels('openai');
    await getModelPricing('gemini', 'gemini-4-carbon');
    await validateFiles('gemini', ['a.pdf']);
    await validateFiles('claude', ['umsatz.xlsx'], true);
    expect(await listJobs()).toEqual([job]);
    await listJobs('rust');
    await getApiKeyStatuses();
    await setApiKey('gemini', 'secret');
    await deleteApiKey('gemini');
    expect(await importLegacyJobs('/tmp/old.json')).toEqual({ imported: 1, updated: 0, total: 1 });
    expect(await startJob(SAMPLE_START_REQUEST)).toBe('lokal/123');
    await cancelJob('batches/abc');
    expect(await deleteJob('batches/abc')).toBe(true);
    await pollJobNow('batches/abc');
    expect(await reuseJobInputs('batches/abc')).toEqual(reused);
    expect(await continueJobConversation('batches/abc', 'prompt-1')).toEqual(reused);
    expect(await updateJobDetails('batches/abc', 'Titel', 'Desc')).toEqual(job);
    expect(await generateJobLabel('batches/abc', 'm', 'high')).toEqual(job);

    expect(tauri.calls).toContainEqual({ cmd: 'list_jobs', args: { search: null } });
    expect(tauri.calls).toContainEqual({
      cmd: 'validate_files',
      args: { provider: 'claude', filenames: ['umsatz.xlsx'], codeExecution: true },
    });
    expect(tauri.calls).toContainEqual({ cmd: 'list_jobs', args: { search: 'rust' } });
    expect(tauri.calls).toContainEqual({ cmd: 'start_job', args: { request: SAMPLE_START_REQUEST } });
    expect(tauri.calls).toContainEqual({
      cmd: 'continue_job_conversation',
      args: { name: 'batches/abc', rowKey: 'prompt-1' },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'update_job_details',
      args: { name: 'batches/abc', label: 'Titel', description: 'Desc' },
    });
    expect(tauri.calls).toContainEqual({
      cmd: 'generate_job_label',
      args: { name: 'batches/abc', nameModel: 'm', nameThink: 'high' },
    });
  });

  it('normalisiert pickFiles für null, string und string[] und reicht Fehler durch', async () => {
    enableTauriRuntime();

    openDialogMock.mockResolvedValueOnce(null);
    expect(await pickFiles()).toEqual([]);

    openDialogMock.mockResolvedValueOnce('/tmp/einzel.pdf');
    expect(await pickFiles()).toEqual(['/tmp/einzel.pdf']);

    openDialogMock.mockResolvedValueOnce(['/tmp/a.pdf', '/tmp/b.txt']);
    expect(await pickFiles()).toEqual(['/tmp/a.pdf', '/tmp/b.txt']);

    expect(openDialogMock).toHaveBeenCalledWith({ multiple: true, directory: false });

    openDialogMock.mockRejectedValueOnce(new Error('Portal nicht erreichbar'));
    await expect(pickFiles()).rejects.toThrow('Portal nicht erreichbar');
  });

  it('übergibt job-event-Payloads und unterstützt Unlisten', async () => {
    const tauri = setupTauriMocks();
    const received: JobEvent[] = [];
    const unlisten = await onJobEvent((ev) => received.push(ev));

    expect(tauri.listenerCount('job-event')).toBe(1);
    const ev: JobEvent = { kind: 'progress', name: 'lokal/1', step: 'Upload läuft' };
    tauri.emitJobEvent(ev);
    expect(received).toEqual([ev]);

    unlisten();
    expect(tauri.listenerCount('job-event')).toBe(0);
    tauri.emitJobEvent({ kind: 'removed', name: 'lokal/1' });
    expect(received).toHaveLength(1);
  });

  it('leitet Artefakt- und Export-Befehle inkl. file_stem-Dateinamen korrekt weiter', async () => {
    const preview = {
      name: 'plot.png',
      kind: 'image',
      mime_type: 'image/png',
      size: 3,
      data_base64: 'UE5H',
    };
    const tauri = setupTauriMocks({
      saveDialogResult: '/tmp/out.md',
      onInvoke(cmd) {
        if (cmd === 'read_artifact_preview') return preview;
        if (cmd === 'open_artifact') return null;
        if (cmd === 'save_artifact_as') return 12;
        if (cmd === 'export_job_markdown') return 42;
        return undefined;
      },
    });

    expect(await readArtifactPreview('batches/a', 'prompt-1', 'f1')).toEqual(preview);
    await openArtifact('batches/a', 'prompt-1', 'f1');
    expect(await saveArtifactAs('batches/a', 'prompt-1', 'f1', 'plot.png')).toBe('/tmp/out.md');
    expect(await exportJobMarkdown('batches/a', 'Bericht -A-B-')).toBe('/tmp/out.md');
    expect(saveDialogMock).toHaveBeenLastCalledWith({
      defaultPath: 'Bericht -A-B-.md',
      filters: [{ name: 'Markdown', extensions: ['md'] }],
    });

    // Leerer file_stem fällt auf ergebnisse.md zurück
    await exportJobMarkdown('batches/a', '   ');
    expect(saveDialogMock).toHaveBeenLastCalledWith({
      defaultPath: 'ergebnisse.md',
      filters: [{ name: 'Markdown', extensions: ['md'] }],
    });

    // Abbruch im Save-Dialog ruft keinen Backend-Command auf
    tauri.setSaveDialogResult(null);
    const exportCalls = tauri.calls.filter((c) => c.cmd === 'export_job_markdown').length;
    expect(await exportJobMarkdown('batches/a', 'Bericht')).toBeNull();
    expect(await saveArtifactAs('batches/a', 'prompt-1', 'f1', 'plot.png')).toBeNull();
    expect(tauri.calls.filter((c) => c.cmd === 'export_job_markdown')).toHaveLength(exportCalls);
  });
});
