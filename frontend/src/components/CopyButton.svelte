<script lang="ts">
  import { t } from '../lib/i18n';

  let { text, onCopied }: { text: string; onCopied?: () => void } = $props();

  let copied = $state(false);
  // Browsers only allow this over HTTPS.
  const possible = !!navigator.clipboard;

  async function copy(): Promise<void> {
    await navigator.clipboard.writeText(text).then(
      () => {
        copied = true;
        onCopied?.();
      },
      () => {},
    );
  }
</script>

{#if possible}
  <button type="button" onclick={copy}>{copied ? $t('copied') : $t('copy')}</button>
{/if}
