<script lang="ts">
  import { api } from '../lib/api';
  import { types, type DocumentType } from '../lib/browse.svelte';
  import { countBooks, explain, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { notices } from '../lib/notices.svelte';
  import Modal from './Modal.svelte';

  // Changes the type of many documents: those chosen, else all those on screen.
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
    /** The documents chosen one by one, if any. */
    chosen: string[] | null;
    /** How many documents are on screen. */
    total: number;
    /** The dialog may have been closed before the answer. */
    onChanged: (isHere: boolean) => void;
    onClose: () => void;
  } = $props();

  let type = $state<DocumentType>();
  const here = presence();
  let busy = $state(false);
  let error = $state('');

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    if (busy || !type) return;
    busy = true;
    error = '';
    try {
      const { changed } = await api.changeTypes(libraryId, filters, type, chosen);
      notices.add({ text: `${$t('change_type_done')} ${$countBooks(changed)}`, error: false });
      onChanged(!here.gone);
    } catch (err) {
      error = $explain(err);
      if (here.gone) tellLate($t('change_type'), error);
      busy = false;
    }
  }
</script>

<Modal title={$t('change_type')} {onClose} {busy}>
  <form onsubmit={save}>
    <p>
      {$t(chosen ? 'change_type_chosen' : 'change_type_shown')}
      <strong>{$countBooks(chosen?.length ?? total)}</strong>.
      {$t('change_type_hint')}
    </p>
    <fieldset>
      <legend>{$t('change_type_to')}</legend>
      {#each types as value (value)}
        <label>
          <input type="radio" name="type" {value} bind:group={type} />{$t(`type_${value}`)}
        </label>
      {/each}
    </fieldset>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" class="ghost" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
      <button type="submit" disabled={busy || !type}>{$t('save')}</button>
    </div>
  </form>
</Modal>

<style>
  p {
    margin: 0 0 var(--space-3);
  }
  fieldset {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: none;
  }
  legend {
    padding: 0 0 var(--space-2);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-4);
  }
</style>
