import type { ExecutionMode, ProviderId, ProviderSpec } from './api';

/** Gibt an, ob die Prompt-Cache-Option für Anbieter und Betriebsart verfügbar ist. */
export function promptCacheApplies(
  spec: ProviderSpec | null | undefined,
  mode: ExecutionMode,
): boolean {
  return Boolean(spec?.supports_prompt_cache && spec.prompt_cache_modes.includes(mode));
}

/** Liefert den Standardwert der Prompt-Cache-Option für Anbieter und Betriebsart. */
export function defaultPromptCache(
  spec: ProviderSpec | null | undefined,
  mode: ExecutionMode,
): boolean {
  return promptCacheApplies(spec, mode) && Boolean(spec?.prompt_cache_default_modes.includes(mode));
}

/** Übernimmt einen gespeicherten Cache-Wert oder fällt auf den Modus-Standard zurück. */
export function resolvePromptCache(
  spec: ProviderSpec | null | undefined,
  mode: ExecutionMode,
  saved: boolean | null | undefined,
): boolean {
  return saved ?? defaultPromptCache(spec, mode);
}

/** Liefert die Badge-Beschriftung für aktiviertes Prompt-Caching eines gespeicherten Jobs. */
export function promptCacheBadgeLabel(provider: ProviderId): string {
  return provider === 'gemini' ? 'Prompt-Cache (5 Min.)' : 'Prompt-Cache (1 Std.)';
}
