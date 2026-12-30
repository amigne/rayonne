<script lang="ts">
  import { copyText } from '../lib/copy';
  import { t } from '../lib/i18n';

  let { text, onCopied }: { text: string; onCopied?: () => void } = $props();

  let copied = $state(false);

  async function copy(): Promise<void> {
    if (!(await copyText(text))) return;
    copied = true;
    onCopied?.();
  }
</script>

<button type="button" onclick={copy}>{copied ? $t('copied') : $t('copy')}</button>
