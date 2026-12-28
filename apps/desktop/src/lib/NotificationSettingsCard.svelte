<script lang="ts">
  import type { SettingsNotice } from './jobState';
  import { sendTestNotification } from './notifications';

  let {
    enabled,
    onToggle,
  }: {
    enabled: boolean;
    onToggle: (enabled: boolean) => void;
  } = $props();

  let sendingTest = $state(false);
  let testNotice = $state<SettingsNotice | null>(null);

  async function onSendTest() {
    sendingTest = true;
    testNotice = null;
    try {
      testNotice = await sendTestNotification();
    } finally {
      sendingTest = false;
    }
  }
</script>

<div class="card" data-testid="notification-settings-card">
  <h2>Desktop-Benachrichtigungen</h2>
  <p class="muted" style="margin-top: 0;">
    Informiert über das System (Ubuntu/Wayland), sobald ein laufender Batch- oder Hintergrund-Job
    einen Endzustand erreicht (fertig, fehlgeschlagen, abgebrochen oder abgelaufen). Ein Klick auf
    die Meldung holt das Fenster nach vorn und öffnet den zugehörigen Eintrag.
  </p>

  <label class="checkbox-row" style="margin-top: 10px;">
    <input
      id="desktop-notifications-checkbox"
      type="checkbox"
      checked={enabled}
      onchange={(e) => onToggle(e.currentTarget.checked)}
    />
    <span>Desktop-Benachrichtigungen bei Job-Abschluss aktivieren</span>
  </label>

  <div class="row" style="margin-top: 10px;">
    <button type="button" class="btn" disabled={sendingTest} onclick={onSendTest}>
      {sendingTest ? 'Sende …' : 'Test-Benachrichtigung senden'}
    </button>
  </div>

  {#if testNotice}
    <div class={['notice', testNotice.kind]} style="margin-top: 10px;">{testNotice.text}</div>
  {/if}
</div>
