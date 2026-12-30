<script lang="ts">
  import { api } from '../lib/api';
  import type { Library } from '../lib/browse.svelte';
  import { explain, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import Modal from './Modal.svelte';

  let {
    onClose,
    onCreated,
  }: {
    onClose: () => void; /** The dialog may have been closed before the answer. */
    onCreated: (lib: Library, isHere: boolean) => void;
  } = $props();

  let name = $state('');
  let busy = $state(false);
  let error = $state('');
  const here = presence();

  async function submit(e: Event): Promise<void> {
    e.preventDefault();
    const value = name.trim();
    if (!value || busy) return;
    busy = true;
    error = '';
    try {
      const lib = await api.createLibrary(value);
      onCreated(lib, !here.gone);
    } catch (err) {
      error = $explain(err);
      if (here.gone) tellLate($t('new_library'), error);
      busy = false;
    }
  }
</script>

<Modal title={$t('new_library')} {onClose} {busy} changed={!!name.trim()}>
  <form class="form" onsubmit={submit}>
    <label class="field">
      <span>{$t('library_name')}</span>
      <input bind:value={name} required maxlength="100" autocomplete="off" />
    </label>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
      <button type="submit" class="primary" disabled={busy || !name.trim()}>
        {busy ? $t('creating') : $t('create')}
      </button>
    </div>
  </form>
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .field span {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-1);
  }
  .error {
    margin: 0;
  }
</style>
