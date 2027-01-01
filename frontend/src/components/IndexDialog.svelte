<script lang="ts">
  import { api, type IndexState, type Progress } from '../lib/api';
  import { explain, fileSize, fill, t, locale } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { repeat } from '../lib/repeat';
  import Modal from './Modal.svelte';

  let { libraryId, onClose }: { libraryId: string; onClose: () => void } = $props();

  let index = $state<IndexState | null>(null);
  let confirming = $state(false);
  let busy = $state(false);
  let error = $state('');
  const here = presence();
  /** Why what is on screen could not be refreshed, the last time. */
  let stale = $state('');

  async function load(): Promise<void> {
    try {
      index = await api.indexState(libraryId);
      stale = '';
    } catch (e) {
      stale = $explain(e);
    }
  }

  $effect(() => {
    return repeat(load, 5000);
  });

  async function start(all: boolean): Promise<void> {
    busy = true;
    error = '';
    try {
      await api.indexLibrary(libraryId, all);
      confirming = false;
      await load();
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t('index'), error);
    }
    busy = false;
  }
</script>

{#snippet bar(label: string, progress: Progress)}
  <label class="bar">
    <span>{label}</span>
    <span class="muted">
      {progress.done.toLocaleString($locale)} / {progress.total.toLocaleString($locale)}
    </span>
    <progress value={progress.total ? progress.done : 1} max={progress.total || 1}></progress>
  </label>
{/snippet}

<Modal title={$t('index')} {onClose} {busy} wide>
  {#if error || stale}<p class="error" role="alert">{error || stale}</p>{/if}
  {#if index}
    {@render bar($t('index_texts'), index.texts)}
    {#if index.model}
      {@render bar($t('index_books'), index.books)}
      {#if index.passages}
        {@render bar($t('index_vectors'), index.vectors)}
      {:else}
        <p class="muted">{$t('index_metadata_only')}</p>
      {/if}
    {:else}
      <p class="muted">{$t('index_not_set_up')}</p>
    {/if}
    {#if index.copies.files}
      <p class="muted">
        {$fill($t('index_copies'), {
          count: index.copies.files.toLocaleString($locale),
          size: $fileSize(index.copies.size),
        })}
      </p>
    {/if}
    {#if index.error}
      <p class="error">{$t('index_stopped')}</p>
    {/if}

    {#if index.failure_count}
      <h3>{$t('index_failures')} ({index.failure_count.toLocaleString($locale)})</h3>
      {#if index.failure_count > index.failures.length}
        <p class="muted">{$t('index_first_failures')}</p>
      {/if}
      <ul>
        {#each index.failures as f (`${f.id} ${f.format}`)}
          <li>
            <strong>{f.title}</strong>
            {#if f.format}({f.format}){/if}
            <span class="muted">{$t(`index_failed_${f.reason}`)}</span>
          </li>
        {/each}
      </ul>
    {/if}

    {#if confirming}
      <p class="error">{$t('index_all_warning')}</p>
      <div class="actions">
        <button class="ghost" disabled={busy} onclick={() => (confirming = false)}>
          {$t('cancel')}
        </button>
        <button class="primary" disabled={busy} onclick={() => start(true)}>
          {$t('index_all')}
        </button>
      </div>
    {:else}
      <div class="actions">
        {#if index.failure_count}
          <button disabled={busy} onclick={() => start(false)}>{$t('index_retry')}</button>
        {/if}
        <button class="ghost" disabled={busy} onclick={() => (confirming = true)}>
          {$t('index_all')}…
        </button>
      </div>
    {/if}
  {:else if !stale}
    <p class="muted">{$t('loading')}</p>
  {/if}
</Modal>

<style>
  .bar {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: var(--space-1) var(--space-3);
    margin-bottom: var(--space-4);
  }
  progress {
    grid-column: 1 / -1;
    width: 100%;
    accent-color: var(--accent);
  }
  h3 {
    margin: var(--space-4) 0 var(--space-2);
    font-size: var(--text-base);
  }
  ul {
    max-height: 14rem;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    list-style: none;
  }
  li {
    padding: var(--space-2) 0;
    overflow-wrap: anywhere;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  li .muted {
    display: block;
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-4);
  }
  .error {
    overflow-wrap: anywhere;
  }
</style>
