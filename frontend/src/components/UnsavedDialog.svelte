<script lang="ts">
  import { t } from '../lib/i18n';
  import { unsaved } from '../lib/unsaved.svelte';
  import Modal from './Modal.svelte';
</script>

{#if unsaved.asking}
  <Modal title={$t('unsaved')} onClose={unsaved.stay}>
    <p>{$t('unsaved_hint')}</p>
    <div class="actions">
      <button onclick={unsaved.stay}>{$t('unsaved_stay')}</button>
      <button class="danger" onclick={unsaved.discard}>{$t('unsaved_discard')}</button>
    </div>
  </Modal>
{/if}

<style>
  p {
    margin: 0 0 var(--space-4);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
