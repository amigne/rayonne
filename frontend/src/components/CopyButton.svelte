<script lang="ts">
  import { copyText } from '../lib/copy';
  import { t } from '../lib/i18n';

  let { text, onCopied }: { text: string; onCopied?: () => void } = $props();

  let copied = $state(false);
  let refused = $state(false);

  async function copy(): Promise<void> {
    copied = await copyText(text);
    refused = !copied;
    if (copied) onCopied?.();
  }
</script>

<button type="button" onclick={copy}>{copied ? $t('copied') : $t('copy')}</button>
{#if refused}<span class="error" role="alert">{$t('copy_refused')}</span>{/if}
