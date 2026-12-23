import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import JobList from './JobList.svelte';
import { makeJobEntry } from '../test/tauriMock';

describe('JobList', () => {
  it('rendert Einträge, markiert die Auswahl und meldet Klick und Suche', async () => {
    const user = userEvent.setup();
    const onSelectJob = vi.fn();
    const onSearchInput = vi.fn();
    const onResetSearch = vi.fn();
    const jobs = [
      makeJobEntry({ name: 'batches/a', label: 'Erster Lauf', model: 'gemini-4-carbon', status: 'running' }),
      makeJobEntry({ name: 'batches/b', label: '', model: 'gemini-4-neon', status: 'succeeded' }),
    ];

    render(JobList, {
      jobs,
      selectedJobName: 'batches/a',
      searchQuery: 'Lauf',
      storedCount: 2,
      totalJobCount: 5,
      hasActiveSearch: true,
      noSearchMatches: false,
      isShowingDemo: false,
      onSearchInput,
      onResetSearch,
      onSelectJob,
    });

    expect(screen.getByText('Treffer: 2 von 5 Einträgen.')).toBeInTheDocument();
    const firstBtn = screen.getByRole('button', { name: /Erster Lauf/ });
    const secondBtn = screen.getByRole('button', { name: /batches\/b/ });
    expect(firstBtn).toHaveClass('selected');
    expect(secondBtn).not.toHaveClass('selected');

    await user.click(secondBtn);
    expect(onSelectJob).toHaveBeenCalledWith('batches/b');

    const input = screen.getByPlaceholderText('Verlauf durchsuchen…');
    expect(input).toHaveAttribute(
      'title',
      'Durchsucht Name, Beschreibung, Prompt, Modell, Datei und ID',
    );
    expect(input).toHaveAttribute(
      'aria-label',
      'Verlauf durchsuchen (Name, Beschreibung, Prompt, Modell, Datei, ID)',
    );
    await user.type(input, '!');
    expect(onSearchInput).toHaveBeenCalledTimes(1);
  });

  it('zeigt Leer-Zustand mit Zurücksetzen-Button bei aktiver Suche ohne Treffer', async () => {
    const user = userEvent.setup();
    const onResetSearch = vi.fn();

    render(JobList, {
      jobs: [],
      selectedJobName: null,
      searchQuery: '  unauffindbar  ',
      storedCount: 0,
      totalJobCount: 3,
      hasActiveSearch: true,
      noSearchMatches: true,
      isShowingDemo: false,
      onSearchInput: vi.fn(),
      onResetSearch,
      onSelectJob: vi.fn(),
    });

    expect(screen.getByText('Treffer: 0 von 3 Einträgen.')).toBeInTheDocument();
    expect(screen.getByText('Kein Eintrag passt zu „unauffindbar“.')).toBeInTheDocument();
    expect(screen.queryByText(/Noch keine Einträge in SQLite/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Suche zurücksetzen' }));
    expect(onResetSearch).toHaveBeenCalledTimes(1);
  });

  it('zeigt den Demo-Hinweis bei leerer Datenbank ohne aktive Suche', () => {
    render(JobList, {
      jobs: [makeJobEntry({ name: 'demo/preview', label: 'Demo-Eintrag' })],
      selectedJobName: 'demo/preview',
      searchQuery: '',
      storedCount: 0,
      totalJobCount: 0,
      hasActiveSearch: false,
      noSearchMatches: false,
      isShowingDemo: true,
      onSearchInput: vi.fn(),
      onResetSearch: vi.fn(),
      onSelectJob: vi.fn(),
    });

    expect(screen.queryByText(/^Treffer:/)).not.toBeInTheDocument();
    expect(screen.getByText(/Noch keine Einträge in SQLite/)).toBeInTheDocument();
    expect(screen.getByText('batch_jobs.json')).toBeInTheDocument();
  });
});
