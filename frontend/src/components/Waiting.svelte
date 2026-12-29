<script lang="ts">
  import { onMount } from 'svelte';
  import type { Received } from '../lib/download';
  import { fileSize, fill, t } from '../lib/i18n';

  // Says what an empty page waits for, over it.
  let { text, received = null }: { text: string; received?: Received | null } = $props();

  /** What comes sooner needs no message, which would only flash. */
  const PATIENCE_MS = 300;
  let shown = $state(false);
  onMount(() => {
    const timer = setTimeout(() => (shown = true), PATIENCE_MS);
    return () => clearTimeout(timer);
  });
  const percent = $derived(
    received?.total ? Math.min(100, Math.floor((received.bytes * 100) / received.total)) : 0,
  );
</script>

{#if shown}
  <div class="waiting">
    <p>{text}</p>
    {#if received?.total}
      <progress value={percent} max="100" aria-label={text}></progress>
      <p class="muted">
        {$fill($t('received_part'), {
          percent,
          received: $fileSize(received.bytes),
          total: $fileSize(received.total),
        })}
      </p>
    {:else if received}
      <p class="muted">{$fileSize(received.bytes)}</p>
    {/if}
  </div>
{/if}

<style>
  .waiting {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    padding: var(--space-3);
    text-align: center;
  }
  p {
    margin: 0;
  }
  progress {
    width: min(100%, 320px);
  }
</style>
