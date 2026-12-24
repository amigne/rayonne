<script lang="ts">
  import { fly, fade } from 'svelte/transition';
  import { api, authBlob, saveBlob } from '../lib/api';
  import { coverVersions } from '../lib/books.svelte';
  import type { Status } from '../lib/browse.svelte';
  import { holdPage, keepFocus } from '../lib/focus';
  import { languageName, locale, t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import EditBookDialog from './EditBookDialog.svelte';
  import Appreciation from './Appreciation.svelte';
  import PersonalExport from './PersonalExport.svelte';
  import ProposalsDialog from './ProposalsDialog.svelte';
  import SimilarBooks from './SimilarBooks.svelte';

  let {
    bookId,
    onRead,
    onClose,
    onChanged,
    onOpen,
  }: {
    bookId: string;
    onRead: (id: string, format: string) => void;
    onClose: () => void;
    /** The book is no longer as the list behind shows it. */
    onChanged: () => void;
    onOpen: (id: string) => void;
  } = $props();

  let book = $state<any>(null);
  let error = $state('');
  let editing = $state(false);
  let completing = $state(false);
  let trashing = $state(false);
  let panel = $state<HTMLElement>();

  const readable = new Set(['EPUB', 'PDF', 'CBZ', 'CBR']);

  $effect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const release = holdPage();
    return () => {
      release();
      previous?.focus({ preventScroll: true });
    };
  });

  // Also when another book is picked: what had the focus is gone.
  $effect(() => {
    void bookId;
    panel?.focus({ preventScroll: true });
  });

  function onKeydown(e: KeyboardEvent): void {
    // The dialog above the drawer comes first, and handles its own keys.
    if (editing || completing) return;
    if (e.key === 'Escape') onClose();
    else keepFocus(e, panel);
  }

  // The drawer shows one book at a time; the id changes when a similar one is picked.
  $effect(() => {
    error = '';
    book = null;
    api
      .book(bookId)
      .then((b) => (book = b))
      .catch((e) => (error = e instanceof Error ? e.message : 'erreur'));
  });

  async function onSaved(): Promise<void> {
    editing = false;
    completing = false;
    coverVersions.set(bookId, (coverVersions.get(bookId) ?? 0) + 1);
    onChanged();
    book = await api.book(bookId);
  }

  async function setStatus(status: Status): Promise<void> {
    error = '';
    const before = book.status;
    book.status = status;
    try {
      await api.setStatus(bookId, status);
      onChanged();
    } catch (e) {
      book.status = before;
      error = e instanceof Error ? e.message : $t('error_generic');
    }
  }

  async function moveToTrash(): Promise<void> {
    trashing = true;
    try {
      await api.trashBook(bookId);
      onChanged();
      onClose();
    } catch (e) {
      error = e instanceof Error ? e.message : $t('error_generic');
      trashing = false;
    }
  }

  /** Custom columns that have a value, ready to display. */
  function customFields(b: any): { label: string; name: string; text: string }[] {
    return (b.custom_columns ?? [])
      .map((c: any) => {
        const values = b.custom
          .filter((v: any) => v.label === c.label)
          .map(({ value }: { value: string }) => {
            if (c.datatype === 'bool') return value === '1' ? $t('yes') : $t('no');
            if (c.datatype === 'rating') return `${Number(value) / 2}/5`;
            if (c.datatype === 'datetime') return value.slice(0, 10);
            return value;
          });
        return { label: c.label, name: c.name, text: values.join(', ') };
      })
      .filter((f: { text: string }) => f.text);
  }

  async function download(format: string): Promise<void> {
    try {
      const blob = await authBlob(`/books/${bookId}/formats/${format}`);
      saveBlob(blob, `${book.title}.${format.toLowerCase()}`);
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  /** The formats the reader can open, in the order the server gives them. */
  const openable = $derived(
    (book?.formats ?? []).filter((f: any) => readable.has(f.format.toUpperCase())),
  );
</script>

<svelte:window onkeydown={onKeydown} />

<button
  class="scrim"
  tabindex="-1"
  aria-label={$t('close')}
  onclick={onClose}
  transition:fade={{ duration: 220 }}
></button>

<div
  class="drawer"
  role="dialog"
  aria-modal="true"
  tabindex="-1"
  bind:this={panel}
  aria-label={book?.title ?? $t('loading')}
  transition:fly={{ x: 480, duration: 300, opacity: 1 }}
>
  <div class="drawer__top">
    <span class="drawer__eyebrow">{book?.library ?? ''}</span>
    <button class="icon-btn" onclick={onClose} aria-label={$t('close')} title={$t('close')}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg>
    </button>
  </div>

  <div class="drawer__body">
    {#if error}<p class="error">{error}</p>{/if}
    {#if !book}
      <p class="muted">{$t('loading')}</p>
    {:else}
      <div class="hero">
        <div class="hero__cover">
          <Cover bookId={book.id} hasCover={book.has_cover} alt={book.title} />
        </div>
        <div class="hero__meta">
          <h2>{book.title}</h2>
          <p class="authors">{(book.authors ?? []).join(', ')}</p>
          {#if book.series}
            <p class="series">{book.series} #{book.series_index}</p>
          {/if}
          {#if book.calibre_rating}
            <p class="stars" aria-label={`${book.calibre_rating}/5`}>
              {#each [1, 2, 3, 4, 5] as n (n)}<span
                  class={n <= book.calibre_rating ? '' : 'off'}>★</span
                >{/each}
            </p>
          {/if}
          {#if (book.tags ?? []).length}
            <p class="tags">
              {#each book.tags as tag (tag)}<span class="tag">{tag}</span>{/each}
            </p>
          {/if}
        </div>
      </div>

      <div class="actions">
        {#each openable as f (f.format)}
          <button class="action action--read" onclick={() => onRead(book.id, f.format)}>
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 4l14 8-14 8V4z" /></svg>
            {$t('read')}{openable.length > 1 ? ` · ${f.format}` : ''}
          </button>
        {/each}
        {#if book.can_write}
          <button class="action" onclick={() => (editing = true)} title={$t('edit_metadata')}>
            <svg viewBox="0 0 24 24" aria-hidden="true"
              ><path d="M4 20h4L18 10l-4-4L4 16v4zM14 6l4 4" /></svg
            >
          </button>
          {#if book.sources.length}
            <button class="action" onclick={() => (completing = true)} title={$t('src_complete')}>
              ✨
            </button>
          {/if}
          <button class="action" onclick={moveToTrash} disabled={trashing} title={$t('move_to_trash')}>
            <svg viewBox="0 0 24 24" aria-hidden="true"
              ><path d="M5 7h14M9 7V5h6v2M7 7l1 13h8l1-13" /></svg
            >
          </button>
        {/if}
      </div>

      <dl class="facts">
        <div>
          <dt>{$t('library')}</dt>
          <dd>{book.library}</dd>
        </div>
        {#if book.publisher}
          <div><dt>{$t('publisher')}</dt><dd>{book.publisher}</dd></div>
        {/if}
        {#if book.pubdate}
          <div><dt>{$t('published')}</dt><dd>{book.pubdate.slice(0, 10)}</dd></div>
        {/if}
        {#if (book.languages ?? []).length}
          <div>
            <dt>{$t('languages')}</dt>
            <dd>{book.languages.map((c: string) => languageName(c, $locale)).join(', ')}</dd>
          </div>
        {/if}
        {#if (book.identifiers ?? []).length}
          <div>
            <dt>{$t('identifiers')}</dt>
            <dd>{book.identifiers.map((i: any) => `${i.type}:${i.val}`).join(', ')}</dd>
          </div>
        {/if}
        {#each customFields(book) as f (f.label)}
          <div><dt>{f.name}</dt><dd>{f.text}</dd></div>
        {/each}
        <div class="facts__status">
          <dt>{$t('reading_status')}</dt>
          <dd>
            <select bind:value={() => book.status, setStatus} aria-label={$t('reading_status')}>
              {#each ['unread', 'reading', 'read'] as status (status)}
                <option value={status}>{$t(`status_${status}`)}</option>
              {/each}
            </select>
          </dd>
        </div>
      </dl>

      {#if (book.formats ?? []).length}
        <div class="formats">
          <h3>{$t('formats')}</h3>
          {#each book.formats ?? [] as f (f.format)}
            <div class="format">
              <span class="format__name">{f.format}</span>
              <span class="spacer"></span>
              {#if readable.has(f.format.toUpperCase())}
                <button class="ghost" onclick={() => onRead(book.id, f.format)}>{$t('read')}</button>
              {/if}
              {#if book.can_download}
                <button class="ghost" onclick={() => download(f.format)}>{$t('download')}</button>
              {/if}
            </div>
          {/each}
        </div>
      {/if}

      {#if book.comments}
        <div class="blurb">
          <h3>{$t('comments')}</h3>
          <p>{book.comments}</p>
        </div>
      {/if}

      <Appreciation
        bookId={book.id}
        formats={(book.formats ?? []).map((f: any) => f.format)}
        {onChanged}
      />
      <PersonalExport bookId={book.id} name={book.title} />

      <SimilarBooks bookId={book.id} {onOpen} />
    {/if}
  </div>
</div>

{#if editing}
  <EditBookDialog {book} onClose={() => (editing = false)} {onSaved} />
{/if}
{#if completing}
  <ProposalsDialog {book} onClose={() => (completing = false)} {onSaved} />
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 40;
    border: none;
    border-radius: 0;
    backdrop-filter: blur(2px);
    cursor: default;
  }
  /* It is a button, but does not look like one, even when hovered. */
  .scrim,
  .scrim:is(:hover, :active):not(:disabled) {
    background: rgba(25, 15, 6, 0.5);
    transform: none;
  }

  .drawer {
    position: fixed;
    top: 0;
    right: 0;
    height: 100%;
    width: min(460px, 94vw);
    z-index: 50;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border-left: 1px solid var(--line);
    box-shadow: var(--shadow-lg);
    outline: none;
  }
  .drawer__top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line-soft);
  }
  .drawer__eyebrow {
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .icon-btn {
    flex: 0 0 auto;
    width: 2rem;
    height: 2rem;
    padding: 0;
    display: grid;
    place-items: center;
    color: var(--muted);
    border-radius: var(--radius-sm);
  }
  .icon-btn svg {
    width: 1.1rem;
    height: 1.1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .drawer__body {
    flex: 1;
    overflow-y: auto;
    overscroll-behavior: contain;
    padding: var(--space-5) var(--space-5) var(--space-8);
  }

  .hero {
    display: flex;
    gap: var(--space-4);
  }
  .hero__cover {
    flex: 0 0 auto;
    width: 132px;
  }
  .hero__cover :global(.cover) {
    width: 100%;
    height: auto;
    aspect-ratio: 2 / 3;
    border-radius: var(--radius-sm);
    box-shadow: var(--shadow-md);
  }
  .hero__meta {
    min-width: 0;
  }
  .hero__meta h2 {
    margin: 0 0 2px;
    font-family: var(--font-serif);
    font-weight: var(--weight-medium);
    font-size: var(--text-xl);
    line-height: 1.2;
  }
  .authors {
    margin: 0;
    color: var(--muted);
  }
  .series {
    margin: 2px 0 0;
    color: var(--faint);
    font-size: var(--text-sm);
  }
  .stars {
    margin: var(--space-2) 0 0;
    color: var(--accent);
    letter-spacing: 1px;
  }
  .stars .off {
    color: var(--line);
  }
  .tags {
    margin: var(--space-3) 0 0;
  }
  .tag {
    display: inline-block;
    margin: 0 6px 6px 0;
    padding: 3px 10px;
    font-size: var(--text-xs);
    color: var(--accent);
    background: var(--accent-weak);
    border-radius: var(--radius-pill);
  }

  .actions {
    display: flex;
    gap: var(--space-2);
    margin: var(--space-5) 0 var(--space-2);
  }
  .action {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
  }
  .action svg {
    width: 1rem;
    height: 1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .action--read {
    flex: 1;
    background: var(--accent);
    color: var(--accent-ink);
    border-color: var(--accent);
    font-weight: var(--weight-medium);
  }
  .action--read svg {
    fill: currentColor;
    stroke: none;
  }
  .action--read:hover:not(:disabled) {
    background: var(--accent-2);
    border-color: var(--accent-2);
    color: var(--accent-ink);
  }

  .facts {
    margin: var(--space-5) 0 0;
    border-top: 1px solid var(--line-soft);
  }
  .facts > div {
    display: flex;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-2) 0;
    border-bottom: 1px solid var(--line-soft);
    font-size: var(--text-sm);
  }
  .facts dt {
    color: var(--muted);
    flex: 0 0 auto;
  }
  .facts dd {
    margin: 0;
    text-align: right;
    min-width: 0;
  }
  .facts__status dd {
    display: flex;
    justify-content: flex-end;
  }
  .facts__status select {
    width: auto;
  }

  .formats {
    margin-top: var(--space-5);
  }
  .formats h3,
  .blurb h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-sm);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--muted);
  }
  .format {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-2) 0;
    border-bottom: 1px solid var(--line-soft);
  }
  .format__name {
    font-weight: var(--weight-medium);
  }
  .format .spacer {
    flex: 1;
  }

  .blurb {
    margin-top: var(--space-5);
  }
  .blurb p {
    margin: 0;
    line-height: 1.65;
  }

  @media (max-width: 760px) {
    .hero__cover {
      width: 108px;
    }
  }
</style>
