<script lang="ts">
  import { api } from '../lib/api';
  import type { Library } from '../lib/browse.svelte';
  import { explain, fill, t } from '../lib/i18n';
  import { moves, writes, type Asked } from '../lib/moves.svelte';
  import Modal from './Modal.svelte';

  // Asks where a book goes, or whether it may leave people without it.
  let { asked }: { asked: Asked } = $props();

  let libraries = $state.raw<Library[] | null>(null);
  let error = $state('');
  let busy = $state(false);

  const others = $derived(
    (libraries ?? []).filter((l) => writes(l) && l.id !== asked.book.library_id),
  );

  $effect(() => {
    if (asked.to) return;
    api.libraries().then(
      (all) => (libraries = all.libraries),
      (e) => (error = $explain(e)),
    );
  });

  async function move(to: Library, confirm: boolean): Promise<void> {
    busy = true;
    await moves.move(asked.book, to, confirm);
    busy = false;
  }
</script>

<Modal title={$t('move_to')} onClose={moves.cancel}>
  {#if asked.to}
    {const to = $derived(asked.to)}
    <p>{$fill($t('move_lost'), { title: asked.book.title, name: to.name })}</p>
    <p>{$t('move_lost_count')}{$t('colon')} <strong>{asked.lost}</strong></p>
    <div class="actions">
      <button class="ghost" onclick={moves.cancel}>{$t('cancel')}</button>
      <button class="primary" disabled={busy} onclick={() => move(to, true)}>
        {$t('move_anyway')}
      </button>
    </div>
  {:else}
    <p>{$fill($t('move_choose'), { title: asked.book.title })}</p>
    {#if error}
      <p class="error" role="alert">{error}</p>
    {:else if !libraries}
      <p class="muted">{$t('loading')}</p>
    {:else if !others.length}
      <p class="muted">{$t('move_nowhere')}</p>
    {/if}
    <ul>
      {#each others as library (library.id)}
        <li>
          <button disabled={busy} onclick={() => move(library, false)}>{library.name}</button>
        </li>
      {/each}
    </ul>
    <div class="actions"><button class="ghost" onclick={moves.cancel}>{$t('cancel')}</button></div>
  {/if}
</Modal>

<style>
  p {
    margin: 0 0 var(--space-3);
    overflow-wrap: anywhere;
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
    gap: var(--space-2);
    margin-top: var(--space-4);
  }
</style>
