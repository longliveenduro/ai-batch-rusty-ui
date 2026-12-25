import type {
  ExecutionMode,
  JobEntry,
  JobEvent,
  JobRow,
  ModelItem,
  ProviderSpec,
  RowFile,
} from './api';
import { splitPrompts } from './talk';

export const STANDARD_EFFORT = 'Standard';

export interface StatusMessage {
  kind: 'ok' | 'err' | 'warn';
  text: string;
}

export interface SettingsNotice {
  kind: 'ok' | 'err';
  text: string;
}

const DEFAULT_BATCH_MAX_TOKENS = 32768;
const DEFAULT_BACKGROUND_MAX_TOKENS = 262144;

export function omitKeys<T>(
  record: Record<string, T>,
  ...keys: (string | null | undefined)[]
): Record<string, T> {
  const next = { ...record };
  for (const key of keys) {
    if (key) delete next[key];
  }
  return next;
}

export function defaultMaxOutputTokens(
  spec: ProviderSpec | undefined,
  mode: ExecutionMode,
): number | null {
  if (!spec) return null;
  if (mode === 'background' && spec.max_output_tokens_background) {
    return DEFAULT_BACKGROUND_MAX_TOKENS;
  }
  return Math.min(DEFAULT_BATCH_MAX_TOKENS, spec.max_output_tokens_batch);
}

export function resolveSelectedJobName(
  rows: JobEntry[],
  currentName: string,
  activeQuery: string,
  demoJobName: string,
  preferredName?: string,
): string {
  if (preferredName && rows.some((j) => j.name === preferredName)) {
    return preferredName;
  }
  if (rows.length > 0) {
    return rows.some((j) => j.name === currentName) ? currentName : rows[0].name;
  }
  return activeQuery ? currentName : demoJobName;
}

export function matchesSubmittedJob(
  event: { name: string; previous_name: string | null },
  lastSubmittedName: string | null,
): boolean {
  if (!lastSubmittedName) return false;
  if (event.name === lastSubmittedName) return true;
  return event.previous_name !== null && event.previous_name === lastSubmittedName;
}

export function buildLabelChosenNotice(
  event: Extract<JobEvent, { kind: 'label_chosen' }>,
): StatusMessage | null {
  if (event.warning) {
    return {
      kind: 'warn',
      text: `${event.warning} Der Eintrag heißt „${event.label}“. Im Tab „Jobs & Ergebnisse“ lässt sich der Name ändern.`,
    };
  }
  if (event.generated) {
    return {
      kind: 'ok',
      text: `Job gestartet. Name aus dem Prompt erzeugt: „${event.label}“. Im Tab „Jobs & Ergebnisse“ lässt er sich ändern.`,
    };
  }
  return null;
}

export function defaultEffortForModel(
  loadedModels: readonly ModelItem[],
  modelName: string,
): string {
  const match = loadedModels.find((m) => m.name === modelName);
  return match?.default_effort || STANDARD_EFFORT;
}

export function countPrompts(promptsText: string): number {
  return splitPrompts(promptsText).length;
}

export function unreadyProviderHint(provider: ProviderSpec | null): string {
  if (!provider || provider.batch_ready) return '';
  if (provider.provider === 'openai') {
    return 'Der OpenAI-Provider ist noch nicht angebunden (folgt mit Issue #4).';
  }
  if (provider.provider === 'claude') {
    return 'Der Claude-Provider ist noch nicht angebunden (folgt mit Issue #5).';
  }
  return `${provider.display_name} ist noch nicht angebunden.`;
}

function replaceRowFile(files: RowFile[], updated: RowFile): RowFile[] {
  return files.map((item) => (item.id === updated.id ? updated : item));
}

function replaceRowsFile(rows: JobRow[], rowKey: string, updated: RowFile): JobRow[] {
  return rows.map((row) =>
    row.key === rowKey ? { ...row, files: replaceRowFile(row.files, updated) } : row,
  );
}

export function replaceJobRowFile(
  jobs: JobEntry[],
  jobName: string,
  rowKey: string,
  updated: RowFile,
): JobEntry[] {
  return jobs.map((job) =>
    job.name === jobName ? { ...job, rows: replaceRowsFile(job.rows, rowKey, updated) } : job,
  );
}
