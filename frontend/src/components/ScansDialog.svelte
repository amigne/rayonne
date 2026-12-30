<script lang="ts">
  import { api } from '../lib/api';
  import { countBooks, explain, fileSize, fill, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { languageName } from '../lib/languages';
  import type { ScansState } from '../lib/scans';
  import { repeat } from '../lib/repeat';
  import Modal from './Modal.svelte';

  // The reading of pages that are only images: turns it on and off, starts it for
  // documents that are already there, and follows it.
  let {
    libraryId,
    filters,
    chosen,
    total,
    onClose,
  }: {
    libraryId: string;
    /** Those that choose the documents on screen. */
    filters: [string, string][];
    /** The documents chosen one by one, if any. */
    chosen: string[] | null;
    /** How many documents are on screen. */
    total: number;
    onClose: () => void;
  } = $props();

  let scans = $state.raw<ScansState | null>(null);
  let again = $state(false);
  let second = $state(false);
  let busy = $state(false);
  let error = $state('');
  const here = presence();
  /** Why what is on screen could not be refreshed, the last time. */
  let stale = $state('');

  const count = $derived(chosen?.length ?? total);

  async function load(): Promise<void> {
    try {
      scans = await api.scans(libraryId);
      stale = '';
    } catch (e) {
      stale = $explain(e);
    }
  }
  $effect(() => {
    return repeat(load, 3000);
  });

  async function change(what: () => Promise<unknown>): Promise<void> {
    busy = true;
    error = '';
    try {
      await what();
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t('scans'), error);
    }
    await load();
    busy = false;
  }
</script>

<Modal title={$t('scans')} {onClose} {busy} wide>
  <p class="muted">{$t('scans_about')}</p>
  {#if error || stale}<p class="error" role="alert">{error || stale}</p>{/if}
  {#if scans}
    {#if scans.engine}
      <p class="muted">
        {$t('scans_languages')}
        {scans.engine.languages.map($languageName).join(', ')}.
      </p>
    {:else}
      <p class="error">{$t('rejected_scans_unavailable')}</p>
    {/if}
    <label class="switch">
      <input
        type="checkbox"
        disabled={busy}
        bind:checked={
          () => scans?.enabled ?? false,
          (enabled) => void change(() => api.setScans(libraryId, enabled))
        }
      />
      {$t('scans_enabled')}
    </label>

    <h3>{$t('completion_existing')}</h3>
    <p>{$fill($t('scans_left'), { count: scans.left, all: scans.files })}</p>
    <label class="switch">
      <input type="checkbox" bind:checked={again} />
      {$t('scans_again')}
    </label>
    {#if scans.second}
      <label class="switch">
        <input type="checkbox" bind:checked={second} />
        {$t('scans_second')}
      </label>
    {/if}
    <div class="actions">
      <button
        disabled={busy || !count || !scans.engine}
        onclick={() => change(() => api.startScans(libraryId, filters, chosen, { again, second }))}
      >
        {$t(chosen ? 'scans_start_chosen' : 'scans_start_shown')} ({$countBooks(count)})
      </button>
    </div>

    <h3>{$t('completion_progress')}</h3>
    {#if scans.waiting}
      <label class="bar">
        <span>{$fill($t('scans_waiting'), { count: scans.waiting })}</span>
        <span class="muted">
          {$fill($t('scans_pages'), { done: scans.pages.done, all: scans.pages.total })}
        </span>
        <progress value={scans.pages.done} max={scans.pages.total || 1}></progress>
      </label>
    {/if}
    {#if scans.second?.pages}
      <p>{$fill($t('scan_second_waiting'), { count: scans.second.pages })}</p>
    {/if}
    {#if scans.waiting || scans.second?.pages}
      <button disabled={busy} onclick={() => change(() => api.stopScans(libraryId))}>
        {$t('scans_stop')}
      </button>
    {:else}
      <p role="status">{$t('completion_idle')}</p>
    {/if}

    {#if scans.copies.files}
      <p class="muted">
        {$fill($t('scans_copies'), {
          count: scans.copies.files,
          size: $fileSize(scans.copies.size),
        })}
      </p>
    {/if}

    {#if scans.problems.length}
      <h3>{$t('scans_problems')}</h3>
      <ul>
        {#each scans.problems as problem (problem.id + problem.format)}
          <li>
            <strong>{problem.title}</strong> ({problem.format})
            <span class="muted">
              {problem.missing
                ? $fill($t('scan_language'), { language: $languageName(problem.missing) })
                : (['failed', 'poor'] as const)
                    .filter((what) => problem[what])
                    .map((what) => $fill($t(`scan_${what}`), { count: problem[what] }))
                    .join(' ')}
            </span>
          </li>
        {/each}
      </ul>
    {/if}
  {:else if !stale}
    <p class="muted">{$t('loading')}</p>
  {/if}
</Modal>

<style>
  .switch {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-2);
  }
  .switch input {
    width: auto;
  }
  h3 {
    margin: var(--space-5) 0 var(--space-2);
  }
  .bar {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: var(--space-1) var(--space-3);
    margin-bottom: var(--space-3);
  }
  progress {
    grid-column: 1 / -1;
    width: 100%;
    accent-color: var(--accent);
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
    border-top: 1px solid var(--line-soft);
    overflow-wrap: anywhere;
  }
  li .muted {
    display: block;
    font-size: var(--text-sm);
  }
</style>
