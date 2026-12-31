<script lang="ts">
  import { hidden } from '../lib/hidden.svelte';
  import { explain, fill, t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  // Says how to see the library again before it goes: afterwards, nothing tells of it.
  let { library, onClose }: { library: { id: string; name: string }; onClose: () => void } =
    $props();

  let busy = $state(false);
  let error = $state('');

  async function hide(): Promise<void> {
    busy = true;
    error = '';
    try {
      await hidden.add(library.id);
      onClose();
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }
</script>

<Modal title={$t('hidden_hide')} {onClose} {busy}>
  <p>{$fill($t('hidden_hide_text'), { name: library.name })}</p>
  <p>{$t('hidden_hide_again')}</p>
  <p class="muted">{$t('hidden_hide_limits')}</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <div class="actions">
    <button class="ghost" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
    <button class="primary" disabled={busy} onclick={hide}>{$t('hidden_hide_do')}</button>
  </div>
</Modal>

<style>
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
