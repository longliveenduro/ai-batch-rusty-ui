import type { ExecutionMode, ProviderId } from './api';

export const DEFAULT_NAME_MODEL = 'gemini-3.5-flash-lite';
export const DEFAULT_NAME_THINK = 'medium';
export const NAME_THINK_LEVELS = ['minimal', 'low', 'medium', 'high'] as const;
export const NAME_SOURCE_CHARS = 1500;

export type NameThinkLevel = (typeof NAME_THINK_LEVELS)[number];

export interface NamingSettings {
  autoName: boolean;
  nameModel: string;
  nameThink: string;
}

export interface AutoNamingBadge {
  label: string;
  tone: '' | 'ok' | 'warn';
}

/** Liefert das kompakte Status-Badge für die zugeklappte „Namen der Einträge“-Box. */
export function describeAutoNamingBadge(
  autoName: boolean,
  geminiKeyConfigured: boolean,
): AutoNamingBadge {
  if (!autoName) return { label: 'Aus', tone: '' };
  if (!geminiKeyConfigured) return { label: 'Key fehlt', tone: 'warn' };
  return { label: 'An', tone: 'ok' };
}

const STORAGE_KEY = 'aibui.naming_settings.v1';

export function defaultNamingSettings(): NamingSettings {
  return {
    autoName: true,
    nameModel: DEFAULT_NAME_MODEL,
    nameThink: DEFAULT_NAME_THINK,
  };
}

function isValidThinkLevel(value: unknown): value is string {
  return typeof value === 'string' && NAME_THINK_LEVELS.includes(value as NameThinkLevel);
}

function parseStoredNaming(raw: string, defaults: NamingSettings): NamingSettings {
  const parsed = JSON.parse(raw) as Partial<NamingSettings>;
  const trimmedModel = typeof parsed.nameModel === 'string' ? parsed.nameModel.trim() : '';
  return {
    autoName: typeof parsed.autoName === 'boolean' ? parsed.autoName : defaults.autoName,
    nameModel: trimmedModel || defaults.nameModel,
    nameThink: isValidThinkLevel(parsed.nameThink) ? parsed.nameThink : defaults.nameThink,
  };
}

/** Lädt die Auto-Naming-Einstellungen robust aus `localStorage` (fällt auf Defaults zurück). */
export function loadNamingSettings(): NamingSettings {
  const defaults = defaultNamingSettings();
  if (typeof window === 'undefined' || !window.localStorage) {
    return defaults;
  }
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    return raw ? parseStoredNaming(raw, defaults) : defaults;
  } catch {
    return defaults;
  }
}

/** Speichert die Auto-Naming-Einstellungen best-effort im WebView-`localStorage`. */
export function saveNamingSettings(settings: NamingSettings): void {
  if (typeof window === 'undefined' || !window.localStorage) {
    return;
  }
  try {
    window.localStorage.setItem(STORAGE_KEY, JSON.stringify(settings));
  } catch {
    // Speicherlimit oder deaktivierter Speicher darf die UI nicht blockieren.
  }
}

/** Erzeugt den Vorschau-Standardnamen `<art>-YYYYMMDD-HHMM` analog `aibui_core::default_label`. */
export function formatDefaultLabel(
  provider: ProviderId,
  mode: ExecutionMode,
  hasBackground: boolean,
  now: Date = new Date(),
): string {
  const prefix = mode === 'background' && hasBackground ? `background-${provider}` : provider;
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${prefix}-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}`;
}
