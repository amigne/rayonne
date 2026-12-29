<script lang="ts">
  import type { Snippet } from 'svelte';
  import { t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  // Asks before something is lost for good.
  let {
    title,
    action,
    onYes,
    onClose,
    children,
  }: {
    title: string;
    /** The button that does it. */
    action: string;
    onYes: () => void;
    onClose: () => void;
    children: Snippet;
  } = $props();
</script>

<Modal {title} {onClose}>
  <p>{@render children()}</p>
  <div class="actions">
    <button onclick={onClose}>{$t('cancel')}</button>
    <button
      class="danger"
      onclick={() => {
        onYes();
        onClose();
      }}
    >
      {action}
    </button>
  </div>
</Modal>

<style>
  p {
    margin: 0 0 var(--space-4);
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
