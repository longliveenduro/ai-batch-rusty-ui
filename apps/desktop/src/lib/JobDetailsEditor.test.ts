import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import JobDetailsEditor from './JobDetailsEditor.svelte';

function baseProps(overrides: Partial<Parameters<typeof JobDetailsEditor>[1]> = {}) {
  return {
    jobName: 'batches/edit-1',
    label: 'Alter Titel',
    description: 'Alte Notiz',
    actionBusy: false,
    geminiKeyConfigured: true,
    onSave: vi.fn(),
    onGenerateLabel: vi.fn(),
    onClose: vi.fn(),
    ...overrides,
  };
}

describe('JobDetailsEditor', () => {
  it('befüllt Felder (inkl. null), speichert, schützt leere Titel und meldet Schließen', async () => {
    const user = userEvent.setup();
    const onSave = vi.fn();
    const onClose = vi.fn();

    render(
      JobDetailsEditor,
      baseProps({ description: null, onSave, onClose }),
    );

    const labelInput = screen.getByLabelText('Name');
    const descriptionInput = screen.getByLabelText('Beschreibung (optional)');
    expect(labelInput).toHaveValue('Alter Titel');
    expect(descriptionInput).toHaveValue('');

    await user.clear(labelInput);
    await user.type(labelInput, 'Neuer Titel');
    await user.type(descriptionInput, 'Neue Notiz');
    await user.click(screen.getByRole('button', { name: 'Speichern' }));
    expect(onSave).toHaveBeenLastCalledWith('batches/edit-1', 'Neuer Titel', 'Neue Notiz');

    await user.clear(labelInput);
    await user.type(labelInput, '   ');
    await user.click(screen.getByRole('button', { name: 'Speichern' }));
    expect(onSave).toHaveBeenLastCalledWith('batches/edit-1', '   ', 'Neue Notiz');
    expect(labelInput).toHaveValue('Alter Titel');

    await user.click(screen.getByRole('button', { name: 'Schließen' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('schützt ungespeicherte Entwürfe, synchronisiert externe Updates und setzt beim Jobwechsel zurück', async () => {
    const user = userEvent.setup();
    const { rerender } = render(JobDetailsEditor, baseProps());

    const labelInput = screen.getByLabelText('Name');
    const descriptionInput = screen.getByLabelText('Beschreibung (optional)');

    // Lokalen Entwurf nur im Namen beginnen
    await user.clear(labelInput);
    await user.type(labelInput, 'Lokaler Entwurf');

    // Externes Update überschreibt den ungespeicherten Namen nicht, aktualisiert aber die unberührte Beschreibung
    await rerender(
      baseProps({ label: 'Externer Titel', description: 'Externe Notiz' }),
    );
    expect(labelInput).toHaveValue('Lokaler Entwurf');
    expect(descriptionInput).toHaveValue('Externe Notiz');

    // Entwurf an persistierten Stand angleichen -> danach synchronisiert auch der Name wieder extern
    await user.clear(labelInput);
    await user.type(labelInput, 'Externer Titel');
    await rerender(
      baseProps({ label: 'Noch neuerer Titel', description: 'Noch neuere Notiz' }),
    );
    expect(labelInput).toHaveValue('Noch neuerer Titel');
    expect(descriptionInput).toHaveValue('Noch neuere Notiz');

    // Jobwechsel setzt beide Felder hart zurück
    await user.clear(labelInput);
    await user.type(labelInput, 'Verworfener Entwurf');
    await rerender(
      baseProps({ jobName: 'batches/edit-2', label: 'Zweiter Job', description: null }),
    );
    expect(labelInput).toHaveValue('Zweiter Job');
    expect(descriptionInput).toHaveValue('');
  });

  it('steuert Auto-Naming anhand von geminiKeyConfigured und actionBusy', async () => {
    const user = userEvent.setup();
    const onGenerateLabel = vi.fn();
    const { rerender } = render(
      JobDetailsEditor,
      baseProps({ geminiKeyConfigured: false, onGenerateLabel }),
    );

    const generateBtn = screen.getByRole('button', { name: 'Name aus dem Prompt erzeugen' });
    expect(generateBtn).toBeDisabled();
    expect(generateBtn).toHaveAttribute('title', expect.stringMatching(/Gemini API-Key/));
    expect(screen.getByText(/Für das Erzeugen fehlt der Gemini API-Key/)).toBeInTheDocument();

    await rerender(baseProps({ geminiKeyConfigured: true, onGenerateLabel }));
    expect(generateBtn).toBeEnabled();
    expect(generateBtn).toHaveAttribute('title', expect.stringMatching(/Namen der Einträge/));
    expect(screen.queryByText(/Für das Erzeugen fehlt der Gemini API-Key/)).not.toBeInTheDocument();

    await user.click(generateBtn);
    expect(onGenerateLabel).toHaveBeenCalledWith('batches/edit-1');

    await rerender(baseProps({ geminiKeyConfigured: true, actionBusy: true, onGenerateLabel }));
    expect(generateBtn).toBeDisabled();
  });
});
