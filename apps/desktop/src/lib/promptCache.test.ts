import { describe, expect, it } from 'vitest';
import { defaultProviders } from '../test/tauriMock';
import {
  defaultPromptCache,
  promptCacheApplies,
  promptCacheBadgeLabel,
  resolvePromptCache,
} from './promptCache';

describe('promptCache', () => {
  const [gemini, openai, claude] = defaultProviders();

  it('wertet Modus-Verfügbarkeit und Standardwerte je Anbieter aus', () => {
    expect(promptCacheApplies(gemini, 'batch')).toBe(false);
    expect(promptCacheApplies(gemini, 'background')).toBe(true);
    expect(promptCacheApplies(gemini, 'live_chat')).toBe(true);
    expect(defaultPromptCache(gemini, 'batch')).toBe(false);
    expect(defaultPromptCache(gemini, 'background')).toBe(false);
    expect(defaultPromptCache(gemini, 'live_chat')).toBe(true);

    expect(promptCacheApplies(claude, 'batch')).toBe(true);
    expect(promptCacheApplies(claude, 'live_chat')).toBe(true);
    expect(defaultPromptCache(claude, 'batch')).toBe(false);
    expect(defaultPromptCache(claude, 'live_chat')).toBe(false);

    expect(promptCacheApplies(openai, 'batch')).toBe(false);
    expect(promptCacheApplies(openai, 'live_chat')).toBe(false);
    expect(defaultPromptCache(openai, 'live_chat')).toBe(false);

    expect(promptCacheApplies(null, 'live_chat')).toBe(false);
    expect(defaultPromptCache(undefined, 'background')).toBe(false);
    expect(resolvePromptCache(gemini, 'live_chat', null)).toBe(true);
    expect(resolvePromptCache(gemini, 'live_chat', false)).toBe(false);
    expect(resolvePromptCache(gemini, 'background', null)).toBe(false);
    expect(resolvePromptCache(gemini, 'background', true)).toBe(true);
  });

  it('liefert anbieterspezifische Badge-Labels', () => {
    expect(promptCacheBadgeLabel('gemini')).toBe('Prompt-Cache (5 Min.)');
    expect(promptCacheBadgeLabel('claude')).toBe('Prompt-Cache (1 Std.)');
    expect(promptCacheBadgeLabel('openai')).toBe('Prompt-Cache (1 Std.)');
  });
});
