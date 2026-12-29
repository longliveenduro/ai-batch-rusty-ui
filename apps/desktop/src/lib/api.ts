import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { exportFileName, type ArtifactKind } from './artifacts';
import type { JobStatus } from './status';

export type ProviderId = 'gemini' | 'openai' | 'claude';
export type ExecutionMode = 'batch' | 'background' | 'live_chat';
export type KeySource = 'keyring' | 'environment' | 'memory';

export interface AppInfo {
  version: string;
  config_dir: string;
  data_dir: string;
  prices_file: string;
  credentials_file: string;
  db_file: string;
  prices_as_of: string;
  efforts_as_of: string;
  price_problems: string[];
  default_name_model: string;
  default_name_think: string;
  name_think_levels: string[];
  name_source_chars: number;
  runtime_mode: 'tauri' | 'browser_mock';
}

export interface ProviderSpec {
  provider: ProviderId;
  display_name: string;
  env_var_name: string;
  supported_modes: ExecutionMode[];
  has_background: boolean;
  batch_ready: boolean;
  live_chat_ready: boolean;
  supports_prompt_cache: boolean;
  prompt_cache_modes: ExecutionMode[];
  prompt_cache_default_modes: ExecutionMode[];
  prompt_cache_label: string | null;
  prompt_cache_hint: string | null;
  prompt_cache_short_label: string | null;
  supports_code_execution: boolean;
  code_execution_label: string | null;
  code_execution_hint: string | null;
  code_execution_cost_hint: string | null;
  max_output_tokens_batch: number;
  max_output_tokens_background: number | null;
  files_hint: string;
  files_hint_code_execution: string | null;
  batch_window: string;
  costs_note: string | null;
}

export interface ModelItem {
  name: string;
  best: boolean;
  custom: boolean;
  efforts: string[];
  default_effort: string | null;
}

export interface PricingRow {
  label: string;
  input: string;
  output: string;
  cache: string;
}

export interface PeriodPricingOverview {
  since: string;
  rows: PricingRow[];
}

export interface ModelPricingOverview {
  model: string;
  custom: boolean;
  rows: PricingRow[];
  later: PeriodPricingOverview[];
}

export interface KeyStatus {
  provider: ProviderId;
  display_name: string;
  env_var_name: string;
  configured: boolean;
  source: KeySource | null;
}

export interface RowFile {
  id: string;
  name: string | null;
  path: string | null;
  size: number | null;
  error: string | null;
}

export interface ArtifactPreview {
  name: string;
  kind: ArtifactKind;
  mime_type: string;
  size: number;
  data_base64: string;
}

export interface FinishNotice {
  warning: string;
  hint: string | null;
}

export interface TokenUsage {
  input: number;
  cached: number;
  thinking: number;
  output: number;
  tool: number;
  raw?: unknown;
}

export interface JobRow {
  key: string;
  prompt: string;
  text: string;
  thinking?: string | null;
  model: string;
  finish: string;
  finish_notice: FinishNotice | null;
  usage: TokenUsage;
  error: unknown;
  secs: number | null;
  files: RowFile[];
}

export interface JobEntry {
  name: string;
  provider: ProviderId;
  mode: ExecutionMode;
  label: string;
  /** Dateisystemsicherer Stamm aus `aibui_core::file_stem` (vorgesehen für M3-Exporte in #7). */
  file_stem: string;
  model: string;
  files: string[];
  file_paths: string[];
  prompts: Record<string, string>;
  system: string;
  think: string;
  max_out: number;
  cache: boolean | null;
  code: boolean | null;
  description: string | null;
  created: string;
  status: JobStatus;
  provider_state: string | null;
  error: unknown;
  estimated_total_usd: string | null;
  rows_usd: Record<string, string>;
  comparison_label: string | null;
  comparison_usd: string | null;
  rows: JobRow[];
}

export interface StartJobRequest {
  provider: ProviderId;
  mode: ExecutionMode;
  model: string;
  label: string;
  file_paths: string[];
  system: string;
  prompts_text: string;
  think: string;
  max_out: number;
  cache: boolean;
  code: boolean;
  auto_name: boolean;
  name_model: string;
  name_think: string;
}

export interface ReusedInputs {
  provider: ProviderId;
  mode: ExecutionMode;
  model: string;
  think: string;
  system: string;
  prompts_text: string;
  max_out: number;
  cache: boolean;
  code: boolean;
  file_paths: string[];
  missing_files: string[];
  note: string;
}

export type JobEvent =
  | { kind: 'progress'; name: string; step: string }
  | { kind: 'updated'; name: string; previous_name: string | null; status: JobStatus }
  | { kind: 'poll_error'; name: string; errors: number; gave_up: boolean; message: string }
  | {
      kind: 'label_chosen';
      name: string;
      previous_name: string | null;
      label: string;
      generated: boolean;
      warning: string | null;
    }
  | { kind: 'removed'; name: string }
  | { kind: 'polled'; name: string; status: JobStatus; provider_state: string }
  | {
      kind: 'finished';
      name: string;
      label: string;
      provider: ProviderId;
      mode: ExecutionMode;
      status: JobStatus;
    };

export interface LiveChatSeedTurn {
  prompt: string;
  text: string;
  thinking: string | null;
  model: string;
}

export interface LiveChatSeed {
  provider: ProviderId;
  model: string;
  label: string;
  system: string;
  think: string;
  max_out: number;
  cache?: boolean;
  code?: boolean;
  file_paths: string[];
  missing_files: string[];
  turns: LiveChatSeedTurn[];
  note: string;
}

export interface SendLiveChatRequest {
  session_id: string | null;
  provider: ProviderId;
  model: string;
  label: string;
  system: string;
  file_paths: string[];
  think: string;
  max_out: number;
  cache?: boolean;
  code?: boolean;
  seed_turns: LiveChatSeedTurn[];
  prompt: string;
  auto_name?: boolean;
  name_model?: string;
  name_think?: string;
}

export interface RetryLiveChatRequest {
  session_id: string;
  provider: ProviderId;
  model: string;
  system: string;
  file_paths: string[];
  think: string;
  max_out: number;
  cache?: boolean;
  code?: boolean;
}

export interface StartedLiveChatTurn {
  session_id: string;
  row_key: string;
}

export type LiveChatEvent =
  | { kind: 'progress'; session_id: string; step: string }
  | { kind: 'thinking_delta'; session_id: string; row_key: string; text: string }
  | { kind: 'text_delta'; session_id: string; row_key: string; text: string }
  | { kind: 'completed'; session_id: string; row_key: string; row: JobRow }
  | { kind: 'cancelled'; session_id: string; row_key: string; row: JobRow }
  | { kind: 'failed'; session_id: string; row_key: string; row: JobRow; message: string };

export interface ImportReport {
  imported: number;
  updated: number;
  total: number;
}

export function isTauriRuntime(): boolean {
  return (
    typeof window !== 'undefined' &&
    '__TAURI_INTERNALS__' in (window as unknown as Record<string, unknown>)
  );
}

const MOCK_PROVIDERS: ProviderSpec[] = [
  {
    provider: 'gemini',
    display_name: 'Gemini',
    env_var_name: 'GEMINI_API_KEY',
    supported_modes: ['batch', 'background', 'live_chat'],
    has_background: true,
    batch_ready: true,
    live_chat_ready: true,
    supports_prompt_cache: true,
    prompt_cache_modes: ['background', 'live_chat'],
    prompt_cache_default_modes: ['live_chat'],
    prompt_cache_label:
      'Implizites Prompt-Caching nutzen (ab 12.01.2027: Schreiben 1,25×, Lesen 0,05× Eingabepreis, mind. 5 Min. gültig)',
    prompt_cache_hint:
      'Lohnt sich bei Mehrrunden-Chats und wiederholten Präfixen ab 4.096 Token. Aus = keine Cache-Schreibvorgänge (cache_control off); vorhandene Cache-Treffer werden weiter rabattiert. Batch-Jobs sind nicht betroffen und cachen weiterhin kostenlos.',
    prompt_cache_short_label: 'Cache (5 Min.)',
    supports_code_execution: true,
    code_execution_label: 'Bilder erzeugen lassen (Code-Ausführung / Matplotlib)',
    code_execution_hint: null,
    code_execution_cost_hint: null,
    max_output_tokens_batch: 32768,
    max_output_tokens_background: 1048576,
    files_hint: 'PDF, Office, Text, Bilder, Audio und Video.',
    files_hint_code_execution: null,
    batch_window: 'Ergebnis nach Minuten bis Stunden, spätestens nach 24 Stunden',
    costs_note:
      'Tool-Use-Token (Code-Ausführung) zählen zum vollen Eingabepreis. Ab 12.01.2027 werden Cache-Schreibvorgänge bei aktiviertem Prompt-Caching (nicht Batch) konservativ mit 1,25× Eingabepreis für alle ungecachten Eingabe-Token ab 4.096 Token geschätzt.',
  },
  {
    provider: 'openai',
    display_name: 'OpenAI',
    env_var_name: 'OPENAI_API_KEY',
    supported_modes: ['batch', 'live_chat'],
    has_background: false,
    batch_ready: false,
    live_chat_ready: true,
    supports_prompt_cache: false,
    prompt_cache_modes: [],
    prompt_cache_default_modes: [],
    prompt_cache_label: null,
    prompt_cache_hint: null,
    prompt_cache_short_label: null,
    supports_code_execution: false,
    code_execution_label: null,
    code_execution_hint: null,
    code_execution_cost_hint: null,
    max_output_tokens_batch: 128000,
    max_output_tokens_background: null,
    files_hint: 'PDF, Office, Text und Bilder.',
    files_hint_code_execution: null,
    batch_window: 'Ergebnis nach Minuten bis Stunden, spätestens nach 24 Stunden',
    costs_note: 'Das Schreiben in den Cache ist nicht eingerechnet.',
  },
  {
    provider: 'claude',
    display_name: 'Claude',
    env_var_name: 'ANTHROPIC_API_KEY',
    supported_modes: ['batch', 'live_chat'],
    has_background: false,
    batch_ready: false,
    live_chat_ready: true,
    supports_prompt_cache: true,
    prompt_cache_modes: ['batch', 'live_chat'],
    prompt_cache_default_modes: [],
    prompt_cache_label: 'Dateien im Prompt-Cache halten (1 Stunde, Schreiben 2× Eingabepreis)',
    prompt_cache_hint: null,
    prompt_cache_short_label: 'Cache (1h)',
    supports_code_execution: true,
    code_execution_label: 'Dateien erzeugen lassen (Code-Ausführung: PDF, Office, Diagramme)',
    code_execution_hint:
      'Hinweis: Nur Dateien direkt auf oberster Ebene in $OUTPUT_DIR erscheinen als Download-Artefakt (bei Bedarf im Prompt angeben).',
    code_execution_cost_hint:
      'Kostenhinweis (Container-Upload): Angehängte Analysedateien (.csv, .tsv, .xlsx, .xls, .json, .xml, .docx, .pptx) werden vorab in die Sandbox geladen und lösen laut Anthropic Container-Abrechnung (mind. 5 Min., außerhalb des Freikontingents 0,05 USD/h) auch dann aus, wenn Claude das Code-Werkzeug im Turn nicht aufruft.',
    max_output_tokens_batch: 128000,
    max_output_tokens_background: null,
    files_hint: 'PDF, Text (auch CSV) und Bilder.',
    files_hint_code_execution:
      'PDF, Text, Bilder sowie Sandbox-Analysedateien (.csv, .tsv, .xlsx, .xls, .json, .xml, .docx, .pptx).',
    batch_window: 'Ergebnis meist innerhalb einer Stunde, spätestens nach 24 Stunden',
    costs_note:
      'Cache-Schreiben ist eingerechnet (1h: 2×, 5m: 1,25×). Sandbox-Containerzeit (auch bei vorab geladenen Analysedateien ohne Tool-Aufruf) steht nicht in der Schätzung.',
  },
];

const MOCK_MODELS: Record<ProviderId, ModelItem[]> = {
  gemini: [
    {
      name: 'gemini-4-carbon',
      best: true,
      custom: false,
      efforts: ['low', 'medium', 'high'],
      default_effort: 'high',
    },
    {
      name: 'gemini-4-neon',
      best: false,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh'],
      default_effort: null,
    },
    {
      name: 'gemini-helium',
      best: false,
      custom: false,
      efforts: ['minimal', 'low', 'medium', 'high', 'xhigh'],
      default_effort: null,
    },
    {
      name: 'gemini-4-hydrogen',
      best: false,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh'],
      default_effort: null,
    },
  ],
  openai: [
    {
      name: 'gpt-6-astra',
      best: false,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
    {
      name: 'gpt-6.3-astra',
      best: true,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
    {
      name: 'gpt-6.2-sol',
      best: false,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
    {
      name: 'gpt-6.1-terra',
      best: false,
      custom: false,
      efforts: ['none', 'low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
    {
      name: 'gpt-6-luna',
      best: false,
      custom: false,
      efforts: ['none', 'low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
  ],
  claude: [
    {
      name: 'claude-fable-5-2',
      best: true,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
    {
      name: 'claude-opus-5-5',
      best: false,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
    {
      name: 'claude-sonnet-5-5',
      best: false,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
    {
      name: 'claude-haiku-5-5',
      best: false,
      custom: false,
      efforts: ['low', 'medium', 'high', 'xhigh', 'max'],
      default_effort: null,
    },
  ],
};

export const APP_VERSION: string = __APP_VERSION__;

export async function getAppInfo(): Promise<AppInfo> {
  if (isTauriRuntime()) return invoke<AppInfo>('app_info');
  return {
    version: APP_VERSION,
    config_dir: '~/.config/ai-batch-rusty-ui',
    data_dir: '~/.local/share/ai-batch-rusty-ui',
    prices_file: '~/.config/ai-batch-rusty-ui/prices.toml',
    credentials_file: '~/.config/ai-batch-rusty-ui/credentials.json',
    db_file: '~/.local/share/ai-batch-rusty-ui/ai-batch-rusty-ui.sqlite',
    prices_as_of: '18.12.2026',
    efforts_as_of: '18.12.2026',
    price_problems: [],
    default_name_model: 'gemini-3.5-flash-lite',
    default_name_think: 'medium',
    name_think_levels: ['minimal', 'low', 'medium', 'high'],
    name_source_chars: 1500,
    runtime_mode: 'browser_mock',
  };
}

export async function focusMainWindow(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke<void>('focus_main_window');
  }
}

export async function listProviders(): Promise<ProviderSpec[]> {
  if (isTauriRuntime()) return invoke<ProviderSpec[]>('list_providers');
  return MOCK_PROVIDERS;
}

export async function listModels(provider: ProviderId): Promise<ModelItem[]> {
  if (isTauriRuntime()) return invoke<ModelItem[]>('list_models', { provider });
  return MOCK_MODELS[provider];
}

export async function getModelPricing(
  provider: ProviderId,
  model: string,
): Promise<ModelPricingOverview | null> {
  if (isTauriRuntime()) return invoke<ModelPricingOverview | null>('model_pricing', { provider, model });
  return {
    model,
    custom: false,
    rows: [
      { label: 'Batch (Vorschau)', input: '2,00', output: '10,00', cache: '0,10' },
      ...(provider === 'gemini'
        ? [{ label: 'Hintergrund (Long Decode)', input: '4,00', output: '20,00', cache: '0,20' }]
        : []),
    ],
    later: [],
  };
}

const CLAUDE_CONTAINER_UPLOAD_EXTENSIONS = new Set([
  '.csv',
  '.tsv',
  '.xlsx',
  '.xls',
  '.json',
  '.xml',
  '.docx',
  '.pptx',
]);
const CLAUDE_CODE_EXECUTION_OFFICE_EXTENSIONS = new Set(['.xlsx', '.xls', '.docx', '.pptx']);
const CLAUDE_ALWAYS_EXCLUDED_OFFICE_EXTENSIONS = new Set(['.doc', '.odt', '.ppt']);

function fileExtensionOf(pathOrName: string): string {
  const parts = pathOrName.split(/[\\/]/);
  const leaf = parts[parts.length - 1];
  const dot = leaf.lastIndexOf('.');
  return dot > 0 ? leaf.slice(dot).toLowerCase() : '';
}

export function isClaudeContainerUploadFile(pathOrName: string): boolean {
  return CLAUDE_CONTAINER_UPLOAD_EXTENSIONS.has(fileExtensionOf(pathOrName));
}

export function activeFilesHint(
  provider: ProviderSpec | null,
  enableCodeExecution: boolean,
): string {
  if (!provider) return '';
  if (enableCodeExecution) return provider.files_hint_code_execution ?? provider.files_hint;
  return provider.files_hint;
}

function validateMockClaudeExtension(
  name: string,
  ext: string,
  codeExecution: boolean,
): string | null {
  if (CLAUDE_ALWAYS_EXCLUDED_OFFICE_EXTENSIONS.has(ext)) {
    return `„${name}“: ${ext}-Dateien nimmt Claude nicht an (Browser-Vorschau).`;
  }
  if (codeExecution) return null;
  return CLAUDE_CODE_EXECUTION_OFFICE_EXTENSIONS.has(ext)
    ? `„${name}“: ${ext}-Dateien nimmt Claude ohne Code-Ausführung nicht an (Browser-Vorschau).`
    : null;
}

function validateMockFilename(
  provider: ProviderId,
  name: string,
  codeExecution: boolean,
): string | null {
  const ext = fileExtensionOf(name);
  if (!ext) {
    return `„${name}“: Ohne Endung lässt sich der Dateityp nicht erkennen.`;
  }
  if (provider === 'claude') {
    return validateMockClaudeExtension(name, ext, codeExecution);
  }
  if (provider !== 'gemini' && ['.mp3', '.wav', '.mp4'].includes(ext)) {
    return `„${name}“: Audio/Video nimmt ${provider} nicht an (Browser-Vorschau).`;
  }
  return null;
}

export async function validateFiles(
  provider: ProviderId,
  filenames: string[],
  codeExecution?: boolean,
): Promise<string[]> {
  const allowCodeOffice = Boolean(codeExecution);
  if (isTauriRuntime()) {
    return invoke<string[]>('validate_files', {
      provider,
      filenames,
      codeExecution: allowCodeOffice,
    });
  }
  return filenames
    .map((name) => validateMockFilename(provider, name, allowCodeOffice))
    .filter((msg): msg is string => msg !== null);
}

export async function listJobs(search?: string): Promise<JobEntry[]> {
  if (isTauriRuntime()) return invoke<JobEntry[]>('list_jobs', { search: search ?? null });
  return [];
}

export async function getApiKeyStatuses(): Promise<KeyStatus[]> {
  if (isTauriRuntime()) return invoke<KeyStatus[]>('get_api_key_statuses');
  return MOCK_PROVIDERS.map((p) => ({
    provider: p.provider,
    display_name: p.display_name,
    env_var_name: p.env_var_name,
    configured: false,
    source: null,
  }));
}

export async function setApiKey(provider: ProviderId, value: string): Promise<void> {
  if (isTauriRuntime()) return invoke<void>('set_api_key', { provider, value });
  throw new Error('Schlüsselbund ist nur in der installierten Desktop-App verfügbar.');
}

export async function deleteApiKey(provider: ProviderId): Promise<void> {
  if (isTauriRuntime()) return invoke<void>('delete_api_key', { provider });
  throw new Error('Schlüsselbund ist nur in der installierten Desktop-App verfügbar.');
}

export async function importLegacyJobs(path: string): Promise<ImportReport> {
  if (isTauriRuntime()) return invoke<ImportReport>('import_legacy_jobs', { path });
  throw new Error('Datei-Import ist nur in der Desktop-App verfügbar.');
}

export async function startJob(request: StartJobRequest): Promise<string> {
  if (isTauriRuntime()) return invoke<string>('start_job', { request });
  throw new Error('Job-Start ist nur in der installierten Desktop-App verfügbar.');
}

export async function cancelJob(name: string): Promise<void> {
  if (isTauriRuntime()) return invoke<void>('cancel_job', { name });
  throw new Error('Job-Abbruch ist nur in der installierten Desktop-App verfügbar.');
}

export async function deleteJob(name: string): Promise<boolean> {
  if (isTauriRuntime()) return invoke<boolean>('delete_job', { name });
  throw new Error('Job-Löschen ist nur in der installierten Desktop-App verfügbar.');
}

export async function pollJobNow(name: string): Promise<void> {
  if (isTauriRuntime()) return invoke<void>('poll_job_now', { name });
  throw new Error('Statusabfrage ist nur in der installierten Desktop-App verfügbar.');
}

export async function reuseJobInputs(name: string): Promise<ReusedInputs> {
  if (isTauriRuntime()) return invoke<ReusedInputs>('reuse_job_inputs', { name });
  throw new Error('Eingaben übernehmen ist nur in der installierten Desktop-App verfügbar.');
}

export async function continueJobConversation(name: string, rowKey: string): Promise<ReusedInputs> {
  if (isTauriRuntime()) return invoke<ReusedInputs>('continue_job_conversation', { name, rowKey });
  throw new Error('Gespräch fortsetzen ist nur in der installierten Desktop-App verfügbar.');
}

export async function updateJobDetails(
  name: string,
  label: string,
  description: string,
): Promise<JobEntry> {
  if (isTauriRuntime()) return invoke<JobEntry>('update_job_details', { name, label, description });
  throw new Error('Bearbeiten ist nur in der installierten Desktop-App verfügbar.');
}

export async function generateJobLabel(
  name: string,
  nameModel: string,
  nameThink: string,
): Promise<JobEntry> {
  if (isTauriRuntime()) return invoke<JobEntry>('generate_job_label', { name, nameModel, nameThink });
  throw new Error('Auto-Naming ist nur in der installierten Desktop-App verfügbar.');
}

export async function pickFiles(): Promise<string[]> {
  if (!isTauriRuntime()) {
    throw new Error('Dateiauswahl ist nur in der installierten Desktop-App verfügbar.');
  }
  const { open } = await import('@tauri-apps/plugin-dialog');
  const selected = await open({ multiple: true, directory: false });
  if (!selected) return [];
  return Array.isArray(selected) ? selected : [selected];
}

export async function readArtifactPreview(
  jobName: string,
  rowKey: string,
  fileId: string,
): Promise<ArtifactPreview> {
  if (isTauriRuntime()) {
    return invoke<ArtifactPreview>('read_artifact_preview', { jobName, rowKey, fileId });
  }
  throw new Error('Artefakt-Vorschau ist nur in der installierten Desktop-App verfügbar.');
}

export async function openArtifact(
  jobName: string,
  rowKey: string,
  fileId: string,
): Promise<void> {
  if (isTauriRuntime()) {
    return invoke<void>('open_artifact', { jobName, rowKey, fileId });
  }
  throw new Error('Öffnen mit System-App ist nur in der installierten Desktop-App verfügbar.');
}

export async function saveArtifactAs(
  jobName: string,
  rowKey: string,
  fileId: string,
  defaultName: string,
): Promise<string | null> {
  if (!isTauriRuntime()) {
    throw new Error('Speichern unter ist nur in der installierten Desktop-App verfügbar.');
  }
  const { save } = await import('@tauri-apps/plugin-dialog');
  const targetPath = await save({ defaultPath: defaultName });
  if (!targetPath) return null;
  await invoke<number>('save_artifact_as', { jobName, rowKey, fileId, targetPath });
  return targetPath;
}

export async function retryArtifactDownload(
  jobName: string,
  rowKey: string,
  fileId: string,
): Promise<RowFile> {
  if (isTauriRuntime()) {
    return invoke<RowFile>('retry_artifact_download', { jobName, rowKey, fileId });
  }
  throw new Error('Artefakt-Nachladen ist nur in der installierten Desktop-App verfügbar.');
}

export async function exportJobMarkdown(
  jobName: string,
  fileStem: string,
): Promise<string | null> {
  if (!isTauriRuntime()) {
    throw new Error('Markdown-Export ist nur in der installierten Desktop-App verfügbar.');
  }
  const { save } = await import('@tauri-apps/plugin-dialog');
  const targetPath = await save({
    defaultPath: exportFileName(fileStem),
    filters: [{ name: 'Markdown', extensions: ['md'] }],
  });
  if (!targetPath) return null;
  await invoke<number>('export_job_markdown', { name: jobName, targetPath });
  return targetPath;
}

export async function onJobEvent(callback: (event: JobEvent) => void): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<JobEvent>('job-event', (event) => callback(event.payload));
}

export async function sendLiveChatMessage(
  request: SendLiveChatRequest,
): Promise<StartedLiveChatTurn> {
  if (isTauriRuntime()) {
    return invoke<StartedLiveChatTurn>('send_live_chat_message', { request });
  }
  throw new Error('Live-Chat ist nur in der installierten Desktop-App verfügbar.');
}

export async function retryLiveChatTurn(
  request: RetryLiveChatRequest,
): Promise<StartedLiveChatTurn> {
  if (isTauriRuntime()) {
    return invoke<StartedLiveChatTurn>('retry_live_chat_turn', { request });
  }
  throw new Error('Live-Chat-Wiederholung ist nur in der installierten Desktop-App verfügbar.');
}

export async function cancelLiveChat(sessionId: string): Promise<boolean> {
  if (isTauriRuntime()) {
    return invoke<boolean>('cancel_live_chat', { sessionId });
  }
  throw new Error('Live-Chat-Abbruch ist nur in der installierten Desktop-App verfügbar.');
}

export async function prepareLiveChatFromRow(
  name: string,
  rowKey: string,
): Promise<LiveChatSeed> {
  if (isTauriRuntime()) {
    return invoke<LiveChatSeed>('prepare_live_chat_from_row', { name, rowKey });
  }
  throw new Error('Live-Chat aus Batch-Antwort ist nur in der installierten Desktop-App verfügbar.');
}

export async function getJob(name: string): Promise<JobEntry> {
  if (isTauriRuntime()) {
    return invoke<JobEntry>('get_job', { name });
  }
  throw new Error('Laden einzelner Einträge ist nur in der installierten Desktop-App verfügbar.');
}

export async function onLiveChatEvent(
  callback: (event: LiveChatEvent) => void,
): Promise<UnlistenFn> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  return listen<LiveChatEvent>('live-chat-event', (event) => callback(event.payload));
}
