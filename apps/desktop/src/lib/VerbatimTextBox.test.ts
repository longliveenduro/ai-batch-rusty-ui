import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import VerbatimTextBox from './VerbatimTextBox.svelte';

describe('VerbatimTextBox', () => {
  it('zeigt Label und unveränderten Text und meldet erfolgreiche Kopie', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    render(VerbatimTextBox, {
      text: 'Zeile 1\n  Zeile 2',
      label: 'Systemanweisung',
      copyAriaLabel: 'Systemanweisung kopieren',
    });

    expect(screen.getByText('Systemanweisung')).toBeInTheDocument();
    const pre = screen.getByText(/Zeile 1/);
    expect(pre.tagName).toBe('PRE');
    expect(pre.textContent).toBe('Zeile 1\n  Zeile 2');

    const copyBtn = screen.getByRole('button', { name: 'Systemanweisung kopieren' });
    expect(copyBtn).toHaveTextContent('Kopieren');
    await user.click(copyBtn);
    expect(writeText).toHaveBeenCalledWith('Zeile 1\n  Zeile 2');
    expect(copyBtn).toHaveTextContent('Kopiert ✓');
  });

  it('zeigt „Fehler“, wenn die Zwischenablage fehlschlägt', async () => {
    const user = userEvent.setup();
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: vi.fn().mockRejectedValue(new Error('denied')) },
    });
    const originalExecCommand = document.execCommand;
    Object.defineProperty(document, 'execCommand', {
      configurable: true,
      value: vi.fn().mockReturnValue(false),
    });

    try {
      render(VerbatimTextBox, { text: 'Nicht kopierbar' });
      const copyBtn = screen.getByRole('button', { name: 'Text kopieren' });
      await user.click(copyBtn);
      expect(copyBtn).toHaveTextContent('Fehler');
    } finally {
      Object.defineProperty(document, 'execCommand', {
        configurable: true,
        value: originalExecCommand,
      });
    }
  });
});
