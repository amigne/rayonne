<script lang="ts">
  import { hidden, HIDE_KEY } from '../lib/hidden.svelte';
  import { fill, t } from '../lib/i18n';

  // Hides the libraries that the password showed. Only there while there are some.
  const text = $derived($fill($t('hidden_now_key'), { key: HIDE_KEY }));
</script>

{#if hidden.libraries.length}
  <button
    class="pill hide-now"
    aria-label={$t('hidden_now')}
    aria-keyshortcuts={HIDE_KEY}
    title={text}
    onclick={() => hidden.hideNow()}
  >
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path
        d="M4 4l16 16M10 6.2A9 9 0 0121 12a13 13 0 01-2.5 3M6.5 7.5A13 13 0 003 12a9.5 9.5 0 0012 5"
      />
    </svg>
    <span class="txt" aria-hidden="true">{$t('hidden_now')} ({HIDE_KEY})</span>
  </button>
{/if}

<style>
  @media (max-width: 1100px) {
    .txt {
      display: none;
    }
  }
</style>
