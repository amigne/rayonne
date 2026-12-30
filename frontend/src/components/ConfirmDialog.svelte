<script lang="ts">
  import { api } from '../lib/api';
  import { countBooks, explain, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { notices } from '../lib/notices.svelte';
  import Modal from './Modal.svelte';

  // Takes the values of many books for right: those chosen, else all those on screen.
  let {
    libraryId,
    filters,
    chosen,
    total,
    onChanged,
    onClose,
  }: {
    libraryId: string;
    /** Those that choose the documents on screen. */
    filters: [string, string][];
    chosen: string[] | null;
    /** How many of the documents on screen are to check. */
    total: number;
    /** The dialog may have been closed before the answer. */
    onChanged: (isHere: boolean) => void;
    onClose: () => void;
  } = $props();

  const here = presence();
  let busy = $state(false);
  let error = $state('');

  async function confirm(): Promise<void> {
    busy = true;
    error = '';
    try {
      const { books } = await api.confirmBooks(libraryId, filters, chosen);
      notices.add({ text: `${$t('check_done')} ${$countBooks(books)}`, error: false });
      onChanged(!here.gone);
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t('check_all'), error);
      busy = false;
    }
  }
</script>

<Modal title={$t('check_all')} {onClose} {busy}>
  <p>
    {$t(chosen ? 'check_all_chosen' : 'check_all_shown')}
    <strong>{$countBooks(chosen?.length ?? total)}</strong>.
  </p>
  <p>{$t('check_all_hint')}</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <div class="actions">
    <button class="ghost" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
    <button class="primary" disabled={busy} onclick={confirm}>{$t('check_confirm')}</button>
  </div>
</Modal>

<style>
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
