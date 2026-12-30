<script lang="ts">
  import { api, type ImportView } from '../lib/api';
  import { countBooks, explain, fill, locale, t } from '../lib/i18n';
  import { duration, isInProgress, isRead, markRead, percent, size } from '../lib/imports';
  import { repeat } from '../lib/repeat';
  import Modal from './Modal.svelte';

  // The last import of a library, for those who can import: how far it is, then its result.
  let {
    libraryId,
    onBooks,
    onAccess,
  }: {
    libraryId: string;
    /** Books arrived. */
    onBooks: () => void;
    /** The source needs a new access: to go on, or for the files that failed. */
    onAccess: (view: ImportView) => void;
  } = $props();

  let view = $state.raw<ImportView | null>(null);
  let error = $state('');
  let busy = $state(false);
  let stopping = $state(false);
  let hidden = $state(false);

  const going = $derived(isInProgress(view));

  /** Shows what the server says, unless another library is on screen since. */
  function show(next: ImportView | null, id: string): void {
    if (id !== libraryId) return;
    const before = view;
    view = next;
    hidden = !!next && !isInProgress(next) && isRead(next);
    if (before && next && before.id === next.id && before.books.done !== next.books.done) onBooks();
    else if (before && next && isInProgress(before) && !isInProgress(next)) onBooks();
  }

  export async function load(): Promise<void> {
    const id = libraryId;
    try {
      show((await api.lastImport(id)).import, id);
    } catch {
      // What is known stays: the import goes on without this page.
    }
  }

  $effect(() => {
    view = null;
    error = '';
    busy = stopping = false;
    void libraryId;
  });
  $effect(() => {
    void libraryId;
    let first = true;
    // Someone else can start one, or this person on another device.
    return repeat(
      async () => {
        if (first || !document.hidden) await load();
        first = false;
      },
      going ? 3000 : 30_000,
    );
  });

  async function act(action: () => Promise<{ import: ImportView | null }>): Promise<void> {
    const id = libraryId;
    busy = true;
    error = '';
    try {
      show((await action()).import, id);
    } catch (e) {
      if (id === libraryId) error = $explain(e);
    }
    if (id === libraryId) busy = stopping = false;
  }

  function again(shown: ImportView): void {
    if (shown.source === 'server') void act(() => api.resumeImport(libraryId));
    else onAccess(shown);
  }

  function describe(file: ImportView['files'][number]): string {
    const reason = $t(`import_file_${file.reason}`);
    // The whole document, or one of its files.
    if (file.reason === 'not_saved') return `${file.title} — ${reason}`;
    return `${file.title} · ${file.format ?? $t('src_cover')} — ${reason}`;
  }

  const time = (date: string): string =>
    new Date(date).toLocaleString($locale, {
      weekday: Date.parse(date) - Date.now() > 12 * 3_600_000 ? 'long' : undefined,
      hour: '2-digit',
      minute: '2-digit',
    });

  /** Only what matters is said aloud: neither the figures, nor each book. */
  const spoken = $derived.by(() => {
    if (!view || hidden) return '';
    if (view.state === 'needs_access') return $t('import_needs_access');
    if (view.state !== 'running') return $t(`import_state_${view.state}`);
    if (view.problem) return $t(`import_wait_${view.problem}`);
    const quarter = Math.floor(percent(view) / 25) * 25;
    return $fill($t('import_spoken'), { percent: quarter });
  });
</script>

<!-- Always there, or screen readers miss the first words. -->
<p class="spoken" role="status">{spoken}</p>

{#if view && !hidden}
  <section class="import" aria-label={$t('import_calibre')}>
    {#if going}
      <div class="head">
        <h2>{$t(view.stopping ? 'import_stopping' : 'import_going')}</h2>
        <span class="muted">
          {#if view.books.total === null}
            {$t('import_reading')}
          {:else}
            {$fill($t('import_books_done'), {
              done: view.books.done,
              total: view.books.total,
            })}
            · {size(view.bytes.done, $locale)} / {size(view.bytes.total ?? 0, $locale)}
          {/if}
        </span>
      </div>
      <progress
        aria-label={$t('import_going')}
        value={view.books.total === null ? undefined : percent(view)}
        max="100"
      ></progress>
      {#if view.state === 'needs_access'}
        <p class="error">{$t('import_needs_access')}</p>
      {:else if view.problem}
        <p>
          {$t(`import_wait_${view.problem}`)}
          {#if view.resume_at}{$fill($t('import_next_try'), { time: time(view.resume_at) })}{/if}
        </p>
      {:else}
        <p class="muted current">
          {#if view.left_seconds !== null}
            {$fill($t('import_left'), { time: duration(view.left_seconds, $locale) })} ·
          {/if}
          {view.title ?? ''}
        </p>
      {/if}
      <p class="muted">{$t('import_can_close')}</p>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button disabled={busy || view.stopping} onclick={() => (stopping = true)}>
          {$t('import_stop')}
        </button>
        {#if view.state === 'needs_access'}
          {#if view.mine}
            <button class="primary" onclick={() => view && onAccess(view)}>
              {$t('import_give_access')}
            </button>
          {/if}
        {:else if view.problem && view.problem !== 'import_turn'}
          <button disabled={busy} onclick={() => act(() => api.resumeImport(libraryId))}>
            {$t('import_try_now')}
          </button>
        {/if}
      </div>
    {:else}
      <h2>{$t(`import_state_${view.state}`)}</h2>
      {#if view.problem}<p class="error">{$t(`import_end_${view.problem}`)}</p>{/if}
      {#if view.state !== 'failed'}
        <ul>
          <li>{$t('import_imported')}{$t('colon')} <strong>{view.outcome.imported}</strong></li>
          <li>
            {$t('import_skipped')}{$t('colon')} <strong>{view.outcome.skipped_duplicates}</strong>
          </li>
          {#if view.outcome.skipped_trashed}
            <li>
              {$t('import_trashed')}{$t('colon')} <strong>{view.outcome.skipped_trashed}</strong>
            </li>
          {/if}
          <li>
            {$t('import_formats_stored')}{$t('colon')}
            <strong>{view.outcome.formats_stored}</strong>
          </li>
          <li>
            {$t('import_covers_stored')}{$t('colon')} <strong>{view.outcome.covers_stored}</strong>
          </li>
          {#if view.outcome.unknown_languages?.length}
            <li>
              {$t('import_unknown_languages')}{$t('colon')}
              <strong>{view.outcome.unknown_languages.join(', ')}</strong>
            </li>
          {/if}
        </ul>
      {/if}
      {#if view.access === 'left'}
        <p class="error" role="alert">{$t('nextcloud_access_left')}</p>
      {:else if view.access === 'leaving'}
        <p class="muted">{$t('import_access_leaving')}</p>
      {/if}
      {#if view.problems}
        <details>
          <summary>{$t('import_problems')} ({view.problems})</summary>
          <ul class="files">
            {#each view.files as file, i (i)}
              <li>{describe(file)}</li>
            {/each}
            {#if view.problems > view.files.length}<li>…</li>{/if}
          </ul>
        </details>
      {/if}
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <!-- Those of a document that is not here are not asked for again. -->
        {#if view.files.some((file) => file.book_id)}
          <button disabled={busy} onclick={() => view && again(view)}>
            {$t('import_retry_files')}
          </button>
        {/if}
        <button
          onclick={() => {
            if (view) markRead(view);
            hidden = true;
          }}
        >
          {$t('close')}
        </button>
      </div>
    {/if}
  </section>
{/if}

{#if stopping && view}
  <Modal title={$t('import_stop')} onClose={() => (stopping = false)} {busy}>
    <p>{$fill($t('import_stop_sure'), { books: $countBooks(view.books.done) })}</p>
    <div class="actions">
      <button disabled={busy} onclick={() => (stopping = false)}>{$t('cancel')}</button>
      <button class="primary" disabled={busy} onclick={() => act(() => api.stopImport(libraryId))}>
        {$t('import_stop')}
      </button>
    </div>
  </Modal>
{/if}

<style>
  .import {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin-bottom: var(--space-4);
    padding: var(--space-4);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--space-1) var(--space-4);
  }
  h2,
  p {
    margin: 0;
  }
  h2 {
    font-size: var(--text-base);
  }
  progress {
    width: 100%;
  }
  .current {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  ul {
    margin: 0;
    padding-left: var(--space-4);
  }
  .files {
    max-height: 12rem;
    overflow: auto;
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  .spoken {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
  }
</style>
