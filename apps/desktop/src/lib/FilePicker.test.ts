import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import FilePicker from './FilePicker.svelte';
import { openDialogMock, setupTauriMocks } from '../test/tauriMock';

describe('FilePicker', () => {
  it('zeigt den Leerzustand ohne „Alle entfernen“-Button', () => {
    render(FilePicker, {
      files: [],
      problems: [],
      providerName: 'Gemini',
      filesHint: 'PDF, Text',
      onChange: vi.fn(),
    });

    expect(screen.getByText(/Keine Datei angehängt/i)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Alle entfernen' })).not.toBeInTheDocument();
  });

  it('dedupliziert neu ausgewählte Dateien und ignoriert Abbruch im Dialog', async () => {
    const user = userEvent.setup();
    const tauri = setupTauriMocks({ dialogResult: null });
    const onChange = vi.fn();

    render(FilePicker, {
      files: ['/tmp/a.pdf'],
      problems: [],
      providerName: 'Gemini',
      filesHint: 'PDF, Text',
      onChange,
    });

    expect(screen.getByText('a.pdf')).toBeInTheDocument();
    expect(screen.getByText('/tmp/a.pdf')).toBeInTheDocument();
    expect(screen.getByText(/Alle 1 Dateityp\(en\) werden von Gemini akzeptiert\./)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(onChange).not.toHaveBeenCalled();

    tauri.setDialogResult(['/tmp/a.pdf', '/tmp/b.txt', '/tmp/b.txt']);
    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(onChange).toHaveBeenCalledWith(['/tmp/a.pdf', '/tmp/b.txt']);
  });

  it('zeigt Dialogfehler sowie Validierungsprobleme und unterstützt Entfernen', async () => {
    const user = userEvent.setup();
    setupTauriMocks();
    openDialogMock.mockRejectedValueOnce(new Error('Dialog fehlgeschlagen'));
    const onChange = vi.fn();

    render(FilePicker, {
      files: ['/tmp/a.pdf', '/tmp/b.zip'],
      problems: ['Problem 1', 'Problem 2'],
      providerName: 'Gemini',
      filesHint: 'PDF, Text',
      onChange,
    });

    expect(screen.getByText('Problem 1')).toBeInTheDocument();
    expect(screen.getByText('Problem 2')).toBeInTheDocument();
    expect(screen.queryByText(/werden von Gemini akzeptiert/)).not.toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'Dateien auswählen…' }));
    expect(await screen.findByText(/Dialog fehlgeschlagen/)).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: 'a.pdf entfernen' }));
    expect(onChange).toHaveBeenCalledWith(['/tmp/b.zip']);

    await user.click(screen.getByRole('button', { name: 'Alle entfernen' }));
    expect(onChange).toHaveBeenCalledWith([]);
  });
});
