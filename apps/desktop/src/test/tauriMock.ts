import { vi } from 'vitest';
import type {
  AppInfo,
  JobEntry,
  JobEvent,
  KeyStatus,
  LiveChatEvent,
  ModelItem,
  ModelPricingOverview,
  ProviderId,
  ProviderSpec,
  ReusedInputs,
} from '../lib/api';
import type { DriveStatus } from '../lib/drive';

type EventHandler<T = unknown> = (event: { event: string; id: number; payload: T }) => void;
export type InvokeHandler = (cmd: string, args?: Record<string, unknown>) => unknown;

export interface InvokeCall {
  cmd: string;
  args: Record<string, unknown> | undefined;
}

export const invokeMock = vi.fn<
  (cmd: string, args?: Record<string, unknown>) => Promise<unknown>
>();
export const listenMock = vi.fn<
  (event: string, handler: EventHandler) => Promise<() => void>
>();
export const openDialogMock = vi.fn<
  (options?: Record<string, unknown>) => Promise<string | string[] | null>
>();
export const saveDialogMock = vi.fn<
  (options?: Record<string, unknown>) => Promise<string | null>
>();
export const isPermissionGrantedMock = vi.fn<() => Promise<boolean>>();
export const requestPermissionMock = vi.fn<() => Promise<string>>();
export const sendNotificationMock = vi.fn<(options: unknown) => void>();
export const onNotificationActionMock = vi.fn<
  (callback: (action: unknown) => void) => Promise<{ unregister: () => Promise<void> }>
>();

const listeners = new Map<string, Set<EventHandler>>();
const notificationActionListeners = new Set<(action: unknown) => void>();
let nextListenerId = 1;

export function enableTauriRuntime(): void {
  (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
}

export function disableTauriRuntime(): void {
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
}

export function defaultAppInfo(): AppInfo {
  return {
    version: '0.1.0',
    config_dir: '/home/test/.config/ai-batch-rusty-ui',
    data_dir: '/home/test/.local/share/ai-batch-rusty-ui',
    prices_file: '/home/test/.config/ai-batch-rusty-ui/prices.toml',
    credentials_file: '/home/test/.config/ai-batch-rusty-ui/credentials.json',
    db_file: '/home/test/.local/share/ai-batch-rusty-ui/ai-batch-rusty-ui.sqlite',
    prices_as_of: '18.12.2026',
    efforts_as_of: '18.12.2026',
    price_problems: [],
    default_name_model: 'gemini-3.5-flash-lite',
    default_name_think: 'medium',
    name_think_levels: ['minimal', 'low', 'medium', 'high'],
    name_source_chars: 1500,
    runtime_mode: 'tauri',
  };
}

export function defaultProviders(): ProviderSpec[] {
  return [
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
      costs_note: null,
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
      code_execution_label: 'Dateien erzeugen lassen (Code-Ausführung)',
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
      costs_note: null,
    },
  ];
}

export function defaultModels(): Record<ProviderId, ModelItem[]> {
  return {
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
    ],
    openai: [
      {
        name: 'gpt-6.3-astra',
        best: true,
        custom: false,
        efforts: ['low', 'medium', 'high'],
        default_effort: null,
      },
    ],
    claude: [
      {
        name: 'claude-fable-5-2',
        best: true,
        custom: false,
        efforts: ['low', 'medium', 'high'],
        default_effort: null,
      },
    ],
  };
}

export function defaultKeyStatuses(configured: Partial<Record<ProviderId, boolean>> = {}): KeyStatus[] {
  return defaultProviders().map((spec) => ({
    provider: spec.provider,
    display_name: spec.display_name,
    env_var_name: spec.env_var_name,
    configured: Boolean(configured[spec.provider]),
    source: configured[spec.provider] ? 'keyring' : null,
  }));
}

export function defaultPricing(model = 'gemini-4-carbon'): ModelPricingOverview {
  return {
    model,
    custom: false,
    rows: [{ label: 'Batch', input: '2,00', output: '10,00', cache: '0,10' }],
    later: [],
  };
}

export function makeJobEntry(overrides: Partial<JobEntry> = {}): JobEntry {
  const label = overrides.label ?? 'Testlauf';
  return {
    name: 'batches/test-1',
    provider: 'gemini',
    mode: 'batch',
    label,
    file_stem: label,
    model: 'gemini-4-carbon',
    files: [],
    file_paths: [],
    prompts: { 'prompt-1': 'Erkläre Rust kurz.' },
    system: 'Antworte kurz.',
    think: 'medium',
    max_out: 32768,
    cache: null,
    code: false,
    description: null,
    created: '2026-12-20T18:00:00',
    status: 'succeeded',
    provider_state: 'JOB_STATE_SUCCEEDED',
    error: null,
    estimated_total_usd: '0.0100',
    rows_usd: { 'prompt-1': '0.0100' },
    comparison_label: 'Im Hintergrund-Modus',
    comparison_usd: '0.0200',
    rows: [
      {
        key: 'prompt-1',
        prompt: 'Erkläre Rust kurz.',
        text: 'Rust ist eine sichere Systemprogrammiersprache.',
        model: 'gemini-4-carbon',
        finish: 'STOP',
        finish_notice: null,
        usage: { input: 100, cached: 0, thinking: 0, output: 20, tool: 0 },
        error: null,
        secs: 5,
        files: [],
      },
    ],
    ...overrides,
  };
}

export function makeReusedInputs(overrides: Partial<ReusedInputs> = {}): ReusedInputs {
  return {
    provider: 'gemini',
    mode: 'batch',
    model: 'gemini-4-carbon',
    think: 'high',
    system: 'Sei präzise.',
    prompts_text: 'Übernommener Prompt',
    max_out: 16384,
    cache: false,
    code: true,
    file_paths: ['/tmp/bericht.pdf'],
    missing_files: [],
    note: 'Eingaben wurden übernommen.',
    ...overrides,
  };
}

export function defaultDriveStatus(): DriveStatus {
  return {
    credentials_configured: false,
    credentials_source: 'none',
    embedded_credentials_available: false,
    custom_credentials_present: false,
    credentials_path: '/home/test/.config/ai-batch-rusty-ui/credentials.json',
    credentials_error: null,
    connected: false,
    token_expired: false,
  };
}

export interface SetupTauriOptions {
  tauriRuntime?: boolean;
  appInfo?: AppInfo;
  providers?: ProviderSpec[];
  models?: Partial<Record<ProviderId, ModelItem[]>>;
  keyStatuses?: KeyStatus[];
  jobs?: JobEntry[];
  onInvoke?: InvokeHandler;
  dialogResult?: string | string[] | null;
  saveDialogResult?: string | null;
}

export interface TauriMockController {
  calls: InvokeCall[];
  emitJobEvent: (payload: JobEvent) => void;
  emitLiveChatEvent: (payload: LiveChatEvent) => void;
  setJobs: (next: JobEntry[]) => void;
  setDialogResult: (next: string | string[] | null) => void;
  setSaveDialogResult: (next: string | null) => void;
  listenerCount: (event?: string) => number;
  emitNotificationAction: (action: unknown) => void;
  notificationActionListenerCount: () => number;
}

export function resetTauriMocks(): void {
  listeners.clear();
  notificationActionListeners.clear();
  nextListenerId = 1;
  invokeMock.mockReset();
  listenMock.mockReset();
  openDialogMock.mockReset();
  saveDialogMock.mockReset();
  isPermissionGrantedMock.mockReset();
  requestPermissionMock.mockReset();
  sendNotificationMock.mockReset();
  onNotificationActionMock.mockReset();
  isPermissionGrantedMock.mockResolvedValue(true);
  requestPermissionMock.mockResolvedValue('granted');
  onNotificationActionMock.mockImplementation(async (callback) => {
    notificationActionListeners.add(callback);
    return {
      unregister: async () => {
        notificationActionListeners.delete(callback);
      },
    };
  });
  disableTauriRuntime();
}

export function setupTauriMocks(options: SetupTauriOptions = {}): TauriMockController {
  resetTauriMocks();
  if (options.tauriRuntime !== false) {
    enableTauriRuntime();
  }

  const calls: InvokeCall[] = [];
  const modelsMap = { ...defaultModels(), ...options.models };
  let jobs = options.jobs ? [...options.jobs] : [];
  let dialogResult: string | string[] | null = options.dialogResult ?? null;
  let saveDialogResult: string | null = options.saveDialogResult ?? null;
  const info = options.appInfo ?? defaultAppInfo();
  const providers = options.providers ?? defaultProviders();
  const keyStatuses = options.keyStatuses ?? defaultKeyStatuses({ gemini: true });

  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    calls.push({ cmd, args });
    if (options.onInvoke) {
      const handled = options.onInvoke(cmd, args);
      if (handled !== undefined) {
        return handled;
      }
    }
    switch (cmd) {
      case 'app_info':
        return info;
      case 'list_providers':
        return providers;
      case 'list_models': {
        const provider = (args?.provider as ProviderId) ?? 'gemini';
        return modelsMap[provider] ?? [];
      }
      case 'model_pricing':
        return defaultPricing((args?.model as string) ?? 'gemini-4-carbon');
      case 'get_api_key_statuses':
        return keyStatuses;
      case 'validate_files':
        return [];
      case 'list_jobs':
        return [...jobs];
      case 'drive_status':
        return defaultDriveStatus();
      case 'drive_discover_credentials':
        return [];
      case 'focus_main_window':
        return null;
      default:
        throw new Error(`Unerwarteter Tauri-Command im Test: ${cmd}`);
    }
  });

  listenMock.mockImplementation(async (eventName: string, handler: EventHandler) => {
    let set = listeners.get(eventName);
    if (!set) {
      set = new Set();
      listeners.set(eventName, set);
    }
    set.add(handler);
    return () => {
      listeners.get(eventName)?.delete(handler);
    };
  });

  openDialogMock.mockImplementation(async () => dialogResult);
  saveDialogMock.mockImplementation(async () => saveDialogResult);

  return {
    calls,
    emitJobEvent(payload: JobEvent) {
      const handlers = listeners.get('job-event');
      if (!handlers) return;
      const id = nextListenerId++;
      for (const handler of handlers) {
        handler({ event: 'job-event', id, payload });
      }
    },
    emitLiveChatEvent(payload: LiveChatEvent) {
      const handlers = listeners.get('live-chat-event');
      if (!handlers) return;
      const id = nextListenerId++;
      for (const handler of handlers) {
        handler({ event: 'live-chat-event', id, payload });
      }
    },
    setJobs(next: JobEntry[]) {
      jobs = [...next];
    },
    setDialogResult(next: string | string[] | null) {
      dialogResult = next;
    },
    setSaveDialogResult(next: string | null) {
      saveDialogResult = next;
    },
    listenerCount(event = 'job-event') {
      return listeners.get(event)?.size ?? 0;
    },
    emitNotificationAction(action: unknown) {
      for (const listener of notificationActionListeners) {
        listener(action);
      }
    },
    notificationActionListenerCount() {
      return notificationActionListeners.size;
    },
  };
}
