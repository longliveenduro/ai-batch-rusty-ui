import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import Sidebar from './Sidebar.svelte';
import { defaultModels, defaultPricing, defaultProviders } from '../test/tauriMock';
import type { KeyStatus, ModelItem, ModelPricingOverview, ProviderSpec } from './api';

type SidebarProps = {
  appVersion?: string;
  providers?: ProviderSpec[];
  selectedProvider?: 'gemini' | 'openai' | 'claude';
  currentProvider?: ProviderSpec | null;
  selectedMode?: 'batch' | 'background' | 'live_chat';
  models?: ModelItem[];
  selectedModel?: string;
  pricing?: ModelPricingOverview | null;
  pricesAsOf?: string | null;
  currentKeyStatus?: KeyStatus | null;
  nameThinkLevels?: readonly string[];
  defaultNameModelPlaceholder?: string;
  geminiKeyConfigured?: boolean;
  autoName?: boolean;
  nameModel?: string;
  nameThink?: string;
  onProviderChange?: (provider: 'gemini' | 'openai' | 'claude') => void;
  onModeChange?: (mode: 'batch' | 'background' | 'live_chat') => void;
  onModelChange?: (model: string) => void;
};

function makeProps(overrides: SidebarProps = {}) {
  const providers = overrides.providers ?? defaultProviders();
  const selectedProvider = overrides.selectedProvider ?? 'gemini';
  return {
    appVersion: overrides.appVersion ?? '0.3.0',
    providers,
    selectedProvider,
    currentProvider:
      overrides.currentProvider !== undefined
        ? overrides.currentProvider
        : (providers.find((p) => p.provider === selectedProvider) ?? null),
    selectedMode: overrides.selectedMode ?? 'batch',
    models: overrides.models ?? defaultModels().gemini,
    selectedModel: overrides.selectedModel ?? 'gemini-4-carbon',
    pricing: overrides.pricing !== undefined ? overrides.pricing : defaultPricing(),
    pricesAsOf: overrides.pricesAsOf !== undefined ? overrides.pricesAsOf : '18.12.2026',
    currentKeyStatus:
      overrides.currentKeyStatus !== undefined
        ? overrides.currentKeyStatus
        : {
            provider: selectedProvider,
            display_name: 'Gemini',
            env_var_name: 'GEMINI_API_KEY',
            configured: true,
            source: 'keyring' as const,
          },
    nameThinkLevels: overrides.nameThinkLevels ?? ['minimal', 'low', 'medium', 'high'],
    defaultNameModelPlaceholder: overrides.defaultNameModelPlaceholder ?? 'gemini-3.5-flash-lite',
    geminiKeyConfigured: overrides.geminiKeyConfigured ?? true,
    autoName: overrides.autoName ?? true,
    nameModel: overrides.nameModel ?? 'gemini-3.5-flash-lite',
    nameThink: overrides.nameThink ?? 'medium',
    onProviderChange: overrides.onProviderChange ?? vi.fn(),
    onModeChange: overrides.onModeChange ?? vi.fn(),
    onModelChange: overrides.onModelChange ?? vi.fn(),
  };
}

describe('Sidebar', () => {
  it('markiert aktiven Anbieter und meldet Anbieter-, Betriebsart- und Modellwechsel', async () => {
    const user = userEvent.setup();
    const onProviderChange = vi.fn();
    const onModeChange = vi.fn();
    const onModelChange = vi.fn();
    const models: ModelItem[] = [
      {
        name: 'gemini-4-carbon',
        best: true,
        custom: false,
        efforts: ['low', 'high'],
        default_effort: 'high',
      },
      { name: 'gemini-custom', best: false, custom: true, efforts: [], default_effort: null },
    ];

    render(
      Sidebar,
      makeProps({
        models,
        onProviderChange,
        onModeChange,
        onModelChange,
      }),
    );

    const geminiBtn = screen.getByRole('button', { name: 'Gemini' });
    const openaiBtn = screen.getByRole('button', { name: 'OpenAI' });
    expect(geminiBtn).toHaveClass('active');
    expect(openaiBtn).not.toHaveClass('active');

    await user.click(openaiBtn);
    expect(onProviderChange).toHaveBeenCalledWith('openai');

    const modeSelect = screen.getByLabelText('Betriebsart');
    expect(within(modeSelect).getByRole('option', { name: /Hintergrund/ })).toBeInTheDocument();
    expect(within(modeSelect).getByRole('option', { name: /Live-Chat/ })).not.toBeDisabled();
    await user.selectOptions(modeSelect, 'background');
    expect(onModeChange).toHaveBeenCalledWith('background');
    await user.selectOptions(modeSelect, 'live_chat');
    expect(onModeChange).toHaveBeenCalledWith('live_chat');

    const modelSelect = screen.getByLabelText('Modell');
    expect(within(modelSelect).getByRole('option', { name: 'gemini-4-carbon ★' })).toBeInTheDocument();
    expect(
      within(modelSelect).getByRole('option', { name: 'gemini-custom (eigen)' }),
    ).toBeInTheDocument();
    await user.selectOptions(modelSelect, 'gemini-custom');
    expect(onModelChange).toHaveBeenCalledWith('gemini-custom');
  });

  it('blendet Hintergrund-Modus ohne Anbieter-Support aus und zeigt Preis-Fallback', () => {
    render(
      Sidebar,
      makeProps({
        selectedProvider: 'openai',
        pricing: null,
        pricesAsOf: null,
        currentKeyStatus: {
          provider: 'openai',
          display_name: 'OpenAI',
          env_var_name: 'OPENAI_API_KEY',
          configured: false,
          source: null,
        },
      }),
    );

    const modeSelect = screen.getByLabelText('Betriebsart');
    expect(within(modeSelect).queryByRole('option', { name: /Hintergrund/ })).not.toBeInTheDocument();
    expect(screen.getByText('Kein Preis hinterlegt.')).toBeInTheDocument();
    expect(screen.getByText('Nicht gesetzt (OPENAI_API_KEY)')).toBeInTheDocument();
  });

  it('zeigt aktuelle Versionsnummer in der Unterzeile, Preistabelle, Key-Quellen, Status-Badge und Auto-Naming-Hinweis', async () => {
    const user = userEvent.setup();
    const { rerender } = render(Sidebar, makeProps());

    expect(screen.getByTestId('app-brand-subtitle')).toHaveTextContent(
      'Ubuntu 26.04 · Wayland · v0.3.0',
    );
    expect(screen.queryByText(/M4/)).not.toBeInTheDocument();
    expect(screen.getByText('Stand: 18.12.2026 · inkl. Denk-Token')).toBeInTheDocument();
    expect(screen.getByText('Konfiguriert (Schlüsselbund)')).toBeInTheDocument();
    expect(
      screen.queryByText('Ohne Gemini API-Key bekommt jeder neue Eintrag den Standardnamen.'),
    ).not.toBeInTheDocument();

    const namingSummary = screen.getByText('Namen der Einträge').closest('summary')!;
    const namingDetails = namingSummary.closest('details')!;
    expect(namingDetails.open).toBe(false);
    expect(within(namingSummary).getByText('An')).toHaveClass('badge', 'ok');

    await rerender(
      makeProps({
        appVersion: 'v0.4.0-rc.1',
        currentKeyStatus: {
          provider: 'gemini',
          display_name: 'Gemini',
          env_var_name: 'GEMINI_API_KEY',
          configured: true,
          source: 'environment',
        },
        geminiKeyConfigured: false,
      }),
    );

    expect(screen.getByTestId('app-brand-subtitle')).toHaveTextContent(
      'Ubuntu 26.04 · Wayland · v0.4.0-rc.1',
    );
    expect(screen.getByText('Konfiguriert (environment)')).toBeInTheDocument();
    expect(within(namingSummary).getByText('Key fehlt')).toHaveClass('badge', 'warn');

    await user.click(namingSummary);
    expect(namingDetails.open).toBe(true);
    expect(
      screen.getByText('Ohne Gemini API-Key bekommt jeder neue Eintrag den Standardnamen.'),
    ).toBeInTheDocument();

    const checkbox = screen.getByRole('checkbox', { name: 'Name aus dem Prompt erzeugen' });
    await user.click(checkbox);
    expect(checkbox).not.toBeChecked();

    await rerender(makeProps({ appVersion: '0.3.0-dev', autoName: false, geminiKeyConfigured: true }));
    expect(screen.getByTestId('app-brand-subtitle')).toHaveTextContent(
      'Ubuntu 26.04 · Wayland · v0.3.0-dev',
    );
    expect(within(namingSummary).getByText('Aus')).toHaveClass('badge');
    expect(within(namingSummary).getByText('Aus')).not.toHaveClass('ok', 'warn');

    await rerender(makeProps({ appVersion: '' }));
    expect(screen.getByTestId('app-brand-subtitle')).toHaveTextContent('Ubuntu 26.04 · Wayland');
    expect(screen.getByTestId('app-brand-subtitle')).not.toHaveTextContent('· v');
  });
});
