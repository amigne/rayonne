<script lang="ts">
  import { t } from '../lib/i18n';

  let { text }: { text: string } = $props();

  let copied = $state(false);
  // Browsers only allow this over HTTPS.
  const possible = !!navigator.clipboard;

  async function copy(): Promise<void> {
    await navigator.clipboard.writeText(text).then(
      () => (copied = true),
      () => {},
    );
  }
</script>

{#if possible}
  <button type="button" onclick={copy}>{copied ? $t('copied') : $t('copy')}</button>
{/if}
