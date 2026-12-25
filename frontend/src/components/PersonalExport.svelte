<script lang="ts">
  import { authBlob, saveBlob } from '../lib/api';
  import { locale, t } from '../lib/i18n';

  // Exports what the user wrote, about one book or all of them.
  let { bookId, name }: { bookId?: string; name?: string } = $props();

  let busy = $state(false);
  let error = $state('');
  const id = $props.id();

  async function save(format: 'markdown' | 'json'): Promise<void> {
    busy = true;
    error = '';
    try {
      // eslint-disable-next-line svelte/prefer-svelte-reactivity -- only used for one request
      const query = new URLSearchParams({ format, lang: $locale });
      if (bookId) query.set('book', bookId);
      const blob = await authBlob(`/me/export?${query}`);
      // Characters that some systems refuse in file names.
      const title = name?.replace(/[\\/:*?"<>|\s]+/g, ' ').trim();
      const file = [$t('export_file'), title].filter(Boolean).join(' - ');
      saveBlob(blob, `${file}.${format === 'json' ? 'json' : 'md'}`);
    } catch (e) {
      error = e instanceof Error ? e.message : $t('error_generic');
    } finally {
      busy = false;
    }
  }
</script>

<div class="export" role="group" aria-labelledby={id}>
  <span class="field__label" {id}>{bookId ? $t('export_mine_book') : $t('export_mine')}</span>
  <div class="buttons">
    <button disabled={busy} onclick={() => save('markdown')}>Markdown</button>
    <button disabled={busy} onclick={() => save('json')}>JSON</button>
  </div>
  {#if !bookId}<span class="muted hint">{$t('export_mine_hint')}</span>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

<style>
  .export {
    margin-top: var(--space-4);
  }
  .buttons {
    display: flex;
    gap: var(--space-2);
    margin: var(--space-1) 0;
  }
  .hint {
    font-size: var(--text-sm);
  }
</style>
