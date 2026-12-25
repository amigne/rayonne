<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { Library } from '../lib/browse.svelte';
  import { t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  let { onClose, onCreated }: { onClose: () => void; onCreated: (lib: Library) => void } = $props();

  let name = $state('');
  let busy = $state(false);
  let error = $state('');

  async function submit(e: Event): Promise<void> {
    e.preventDefault();
    const value = name.trim();
    if (!value || busy) return;
    busy = true;
    error = '';
    try {
      const lib = await api.createLibrary(value);
      onCreated(lib);
    } catch (err) {
      error = err instanceof ApiError || err instanceof Error ? err.message : $t('error_generic');
      busy = false;
    }
  }
</script>

<Modal title={$t('new_library')} {onClose}>
  <form class="form" onsubmit={submit}>
    <label class="field">
      <span>{$t('library_name')}</span>
      <input bind:value={name} required autocomplete="off" />
    </label>
    {#if error}<p class="error">{error}</p>{/if}
    <div class="actions">
      <button type="button" onclick={onClose}>{$t('cancel')}</button>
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
    gap: 0.75rem;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  .field span {
    font-size: 0.85rem;
    color: var(--muted, #666);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
    margin-top: 0.25rem;
  }
  .error {
    margin: 0;
    color: var(--danger, #c0392b);
  }
</style>
