<script lang="ts">
  import { t } from '../lib/i18n';
  import { whyMissing, type Reason } from '../lib/parts';

  let {
    error,
    text,
    onReload,
  }: {
    /** For developers. */
    error: unknown;
    /** What is missing, when nothing tells why. */
    text: string;
    onReload: () => void;
  } = $props();

  let why = $state<Reason>();
  $effect(() => {
    console.error('A part of the interface could not be loaded:', error);
    void whyMissing().then((reason) => (why = reason));
  });
</script>

{#if why}
  <div role="alert">
    <p class={{ error: why !== 'new_version' }}>
      {why === 'new_version'
        ? $t('part_outdated')
        : why === 'no_answer'
          ? $t('error_network')
          : text}
    </p>
    <button type="button" onclick={onReload}>
      {$t(why === 'new_version' ? 'part_reload' : 'part_retry')}
    </button>
  </div>
{/if}
