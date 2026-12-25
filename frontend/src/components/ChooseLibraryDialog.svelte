<script lang="ts">
  import type { Library } from '../lib/browse.svelte';
  import { fill, t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  let {
    libraries,
    count,
    onChoose,
    onClose,
  }: {
    libraries: Library[];
    /** How many files are waiting. */
    count: number;
    onChoose: (library: Library) => void;
    onClose: () => void;
  } = $props();
</script>

<Modal title={$t('drop_choose')} {onClose}>
  <p>{$fill($t('drop_choose_hint'), { count })}</p>
  <ul>
    {#each libraries as library (library.id)}
      <li><button onclick={() => onChoose(library)}>{library.name}</button></li>
    {/each}
  </ul>
  <div class="actions"><button onclick={onClose}>{$t('cancel')}</button></div>
</Modal>

<style>
  p {
    margin: 0 0 var(--space-3);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  li button {
    width: 100%;
    text-align: left;
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    margin-top: var(--space-4);
  }
</style>
