<script lang="ts">
  import type { JobEntry } from './api';
  import {
    POLL_INTERVAL_SECONDS,
    elapsedSince,
    expectedDurationHint,
    formatClockTime,
    formatElapsed,
    formatSecondsAgo,
    isCheckStale,
    providerStateLabel,
  } from './runningStatus';

  let {
    job,
    lastCheckedAt,
    isDemo,
    actionBusy,
    onPollNow,
  }: {
    job: JobEntry;
    lastCheckedAt: number | undefined;
    isDemo: boolean;
    actionBusy: boolean;
    onPollNow: (name: string) => void;
  } = $props();

  let now = $state(Date.now());

  $effect(() => {
    const id = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(id);
  });

  const stateLabel = $derived(providerStateLabel(job.provider_state));
  const elapsed = $derived(elapsedSince(job.created, now));
  const stale = $derived(isCheckStale(lastCheckedAt, now));
  const hint = $derived(expectedDurationHint(job.provider, job.mode));
</script>

<div class="notice" role="status" aria-live="polite" style="margin-top: 14px;">
  <div>
    <strong>{stateLabel}</strong>
    {#if job.provider_state}
      (Anbieter-Status: <code>{job.provider_state}</code>)
    {/if}
  </div>
  <div class="muted" style="margin-top: 4px;">
    {#if elapsed !== null}
      Läuft seit {formatElapsed(elapsed)} ·
    {/if}
    {#if lastCheckedAt !== undefined}
      Zuletzt erfolgreich geprüft: {formatSecondsAgo(now - lastCheckedAt)} ({formatClockTime(
        lastCheckedAt,
      )})
    {:else}
      Noch keine erfolgreiche Prüfung seit dem Öffnen der App – die nächste folgt in Kürze.
    {/if}
    · automatische Prüfung alle {POLL_INTERVAL_SECONDS} Sekunden
  </div>
  {#if hint}
    <p class="muted" style="margin: 6px 0 0;">{hint}</p>
  {/if}
  <p class="muted" style="margin: 6px 0 0;">
    Der Job läuft beim Anbieter weiter, auch wenn die App geschlossen wird; beim nächsten Start
    wird der Status automatisch weiter geprüft.
  </p>
  {#if stale}
    <div class="notice warn" style="margin-top: 8px;">
      Seit über einer Minute keine erfolgreiche Statusabfrage – Internetverbindung prüfen oder
      „Jetzt prüfen“ klicken.
    </div>
  {/if}
  {#if !isDemo}
    <div class="row" style="margin-top: 8px;">
      <button type="button" class="btn" disabled={actionBusy} onclick={() => onPollNow(job.name)}>
        Jetzt prüfen
      </button>
    </div>
  {/if}
</div>
