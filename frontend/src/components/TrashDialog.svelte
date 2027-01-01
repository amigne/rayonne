<script lang="ts">
  import { untrack } from 'svelte';
  import { api, type TrashedBook } from '../lib/api';
  import { explain, shownTitle, t, locale } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import Modal from './Modal.svelte';

  let {
    libraryId,
    canPurge,
    onClose,
    onRestored,
  }: {
    libraryId: string;
    canPurge: boolean;
    onClose: () => void;
    onRestored: () => void;
  } = $props();

  let books = $state<TrashedBook[] | null>(null);
  let more = $state(false);
  let loading = $state(false);
  let confirming = $state('');
  let busy = $state(false);
  let error = $state('');
  const here = presence();

  $effect(() => {
    void libraryId;
    untrack(() => void load());
  });

  async function load(): Promise<void> {
    if (loading) return;
    loading = true;
    error = '';
    try {
      const shown = books ?? [];
      const next = await api.trash(libraryId, shown.length);
      // Other people can move books in the meantime.
      const known = new Set((books ?? []).map((b) => b.id));
      books = [...(books ?? []), ...next.books.filter((b) => !known.has(b.id))];
      more = next.more;
    } catch (e) {
      fail(e);
    }
    loading = false;
  }

  function fail(e: unknown): void {
    error = $explain(e);
  }

  async function remove(id: string, action: (id: string) => Promise<unknown>): Promise<boolean> {
    busy = true;
    error = '';
    let done = false;
    try {
      await action(id);
      books = (books ?? []).filter((b) => b.id !== id);
      confirming = '';
      done = true;
      if (more && books.length === 0) void load();
    } catch (e) {
      fail(e);
      if (here.gone) tellLate($t('trash'), error);
    }
    busy = false;
    return done;
  }

  async function restore(id: string): Promise<void> {
    if (await remove(id, api.restoreBook)) onRestored();
  }
</script>

<Modal title={$t('trash')} {onClose} {busy} wide>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if books?.length === 0 && !more}
    <p class="muted">{$t('trash_empty')}</p>
  {:else if books}
    <ul>
      {#each books as b (b.id)}
        <li>
          <div class="book">
            <strong>{$shownTitle(b)}</strong>
            <span class="muted">
              {[
                ...b.authors,
                `${$t('trashed_on')} ${new Date(b.deleted_at).toLocaleDateString($locale)}`,
              ].join(' · ')}
            </span>
          </div>
          {#if confirming === b.id}
            <p class="warning">{$t('purge_warning')}</p>
            <div class="actions">
              <button class="ghost" disabled={busy} onclick={() => (confirming = '')}>
                {$t('cancel')}
              </button>
              <button class="danger" disabled={busy} onclick={() => remove(b.id, api.purgeBook)}>
                {$t('purge')}
              </button>
            </div>
          {:else}
            <div class="actions">
              <button disabled={busy} onclick={() => restore(b.id)}>{$t('restore')}</button>
              {#if canPurge}
                <button class="ghost" disabled={busy} onclick={() => (confirming = b.id)}>
                  {$t('purge')}…
                </button>
              {/if}
            </div>
          {/if}
        </li>
      {/each}
    </ul>
    {#if more}
      <button class="ghost" disabled={busy || loading} onclick={load}>{$t('show_more')}</button>
    {/if}
  {:else if !error}
    <p class="muted">{$t('loading')}</p>
  {/if}
</Modal>

<style>
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2) var(--space-4);
    padding: var(--space-3) 0;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .book {
    display: flex;
    flex-direction: column;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .book .muted {
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-left: auto;
  }
  .warning {
    flex-basis: 100%;
    margin: 0;
  }
  .warning,
  .error {
    color: var(--danger);
  }
</style>
