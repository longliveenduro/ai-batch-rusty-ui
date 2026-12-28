import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import NotificationSettingsCard from './NotificationSettingsCard.svelte';
import {
  enableTauriRuntime,
  resetTauriMocks,
  sendNotificationMock,
} from '../test/tauriMock';

describe('NotificationSettingsCard', () => {
  beforeEach(() => {
    resetTauriMocks();
    enableTauriRuntime();
  });

  it('zeigt Checkbox-Status und meldet Änderungen über onToggle', async () => {
    const user = userEvent.setup();
    const onToggle = vi.fn();

    const { rerender } = render(NotificationSettingsCard, {
      enabled: true,
      onToggle,
    });

    const checkbox = screen.getByRole('checkbox', {
      name: 'Desktop-Benachrichtigungen bei Job-Abschluss aktivieren',
    });
    expect(checkbox).toBeChecked();

    await user.click(checkbox);
    expect(onToggle).toHaveBeenCalledWith(false);

    await rerender({ enabled: false, onToggle });
    expect(checkbox).not.toBeChecked();
  });

  it('sendet eine Test-Benachrichtigung und zeigt Erfolgs- oder Fehlermeldung', async () => {
    const user = userEvent.setup();
    render(NotificationSettingsCard, {
      enabled: true,
      onToggle: vi.fn(),
    });

    const testBtn = screen.getByRole('button', { name: 'Test-Benachrichtigung senden' });
    await user.click(testBtn);
    expect(sendNotificationMock).toHaveBeenCalledWith({
      title: 'AI Batch Rusty UI',
      body: 'Test-Benachrichtigung: Desktop-Benachrichtigungen sind aktiv.',
    });
    expect(
      await screen.findByText('Test-Benachrichtigung wurde an das System gesendet.'),
    ).toHaveClass('notice', 'ok');

    sendNotificationMock.mockImplementationOnce(() => {
      throw new Error('Kein Benachrichtigungsdienst');
    });
    await user.click(testBtn);
    expect(
      await screen.findByText(/Test-Benachrichtigung fehlgeschlagen: Kein Benachrichtigungsdienst/),
    ).toHaveClass('notice', 'err');
  });
});
