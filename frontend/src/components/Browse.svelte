<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { api } from '../lib/api';
  import {
    browse,
    countFilters,
    filterParams,
    noFilters,
    place,
    sorts,
    type ViewMode,
  } from '../lib/browse.svelte';
  import { BookPages } from '../lib/books.svelte';
  import { explain, locale, t } from '../lib/i18n';
  import type { Passage, SearchResult } from '../lib/search';
  import BookFilters from './BookFilters.svelte';
  import BookList from './BookList.svelte';
  import Cover from './Cover.svelte';
  import SearchResults from './SearchResults.svelte';
  import NewLibraryDialog from './NewLibraryDialog.svelte';
  import ExportCalibreDialog from './ExportCalibreDialog.svelte';
  import ImportCalibreDialog from './ImportCalibreDialog.svelte';
  import AddBookDialog from './AddBookDialog.svelte';
  import AuditLog from './AuditLog.svelte';
  import IndexDialog from './IndexDialog.svelte';
  import LibraryMembers from './LibraryMembers.svelte';
  import Modal from './Modal.svelte';
  import TrashDialog from './TrashDialog.svelte';

  let {
    onOpen,
    onRead,
  }: {
    onOpen: (bookId: string) => void;
    onRead: (bookId: string, passage: Passage) => void;
  } = $props();

  /** Books shown by a search, which only gives the best ones. */
  const BEST = 24;

  let libraries = $state<any[]>([]);
  let books = $state.raw<BookPages | null>(null);
  let results = $state<SearchResult[]>([]);
  let meaningFailed = $state(false);
  /** Text in the search box, which is only looked for after a pause. */
  let q = $state(browse.query);
  let loading = $state(false);
  let error = $state('');
  let showNewLibrary = $state(false);
  let showImport = $state(false);
  let showExport = $state(false);
  let serverPaths = $state(false);
  let showAddBook = $state(false);
  let showTrash = $state(false);
  let showIndex = $state(false);
  let showAudit = $state(false);
  let showMembers = $state(false);

  // The user's role in the selected library: writers add books, admins import.
  const currentRole = $derived(libraries.find((l) => l.id === browse.library)?.role);
  const canWrite = $derived(currentRole === 'read_write' || currentRole === 'admin');

  async function onLibraryCreated(lib: { id: string }): Promise<void> {
    showNewLibrary = false;
    await loadLibraries();
    if (lib?.id) changeLibrary(lib.id);
  }

  async function onImported(): Promise<void> {
    await loadBooks();
    await loadRecommendations(browse.library);
  }

  const modes: ViewMode[] = ['list', 'grid', 'shelves', 'carousel'];

  async function loadLibraries(): Promise<void> {
    try {
      const r = await api.libraries();
      libraries = r.libraries ?? [];
      serverPaths = r.server_paths ?? false;
      // The first one, also when access to the current one was given up.
      if (!libraries.some((l) => l.id === browse.library)) changeLibrary(libraries[0]?.id ?? '');
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  /** The names to filter by are not the same in another library. */
  function changeLibrary(id: string): void {
    browse.library = id;
    browse.filters = noFilters();
  }

  /** Everything that decides which books are shown, and in which order. */
  const request = $derived({
    library: browse.library,
    query: browse.query,
    filters: filterParams(browse.filters),
    order: [
      ['sort', browse.sort],
      ['order', browse.descending ? 'desc' : 'asc'],
    ] as [string, string][],
  });
  const filterCount = $derived(countFilters(browse.filters));

  // Answers may arrive out of order while the user is typing.
  let lastRequest = 0;
  /** Search text of the results on screen. */
  let shownQuery = $state('');

  /** Shows the books of a library, or those that match the search text. */
  async function loadBooks(): Promise<void> {
    const { library, query, filters, order } = request;
    if (!library) return;
    const number = ++lastRequest;
    loading = true;
    error = '';
    try {
      if (query) {
        const r = await api.search(library, query, filters, BEST);
        if (number !== lastRequest) return;
        results = r.results;
        meaningFailed = r.meaning === 'failed';
      } else {
        const next = new BookPages(library, [...filters, ...order]);
        const start = place.current?.index ?? 0;
        await next.load(start, start);
        if (number !== lastRequest) return;
        if (next.error) throw next.error;
        books = next;
      }
      shownQuery = query;
    } catch (e) {
      if (number === lastRequest) error = $explain(e);
    }
    if (number === lastRequest) loading = false;
  }

  async function loadRecommendations(library: string): Promise<void> {
    if (!library) return;
    const found = await api.recommendations(library).catch(() => null);
    if (library === browse.library) {
      browse.recommended = { library, books: found?.results ?? [] };
    }
  }
  const recommended = $derived(
    browse.recommended.library === browse.library ? browse.recommended.books : [],
  );

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function onSearch(): void {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => (browse.query = q.trim()), 300);
  }
  onDestroy(() => clearTimeout(searchTimer));

  $effect(() => {
    loadLibraries();
  });
  // The place in the list is kept until something else is asked for.
  let asked = '';
  $effect(() => {
    const now = JSON.stringify(request);
    if (now === asked) return;
    if (asked) place.current = null;
    asked = now;
    untrack(loadBooks);
  });
  $effect(() => {
    loadRecommendations(browse.library);
  });

  // The results of a search are few: scrolling the page is enough to go back.
  let resultsPlaced = !browse.query;
  $effect(() => {
    if (!shownQuery || resultsPlaced) return;
    resultsPlaced = true;
    window.scrollTo(0, place.current?.page ?? 0);
  });
  function onScroll(): void {
    if (shownQuery && resultsPlaced) {
      place.current = { index: 0, offset: 0, page: window.scrollY };
    }
  }

  function changeSort(): void {
    // The latest books and the best ones are what one looks for.
    browse.descending = browse.sort === 'added' || browse.sort === 'rating';
  }

  /** "1 book", "50,000 books". */
  const counted = $derived.by(() => {
    const number = shownQuery ? results.length : (books?.total ?? 0);
    const text = new Intl.NumberFormat($locale).format(number);
    if (shownQuery && number === BEST) return `${text} ${$t('best_results')}`;
    const one = new Intl.PluralRules($locale).select(number) === 'one';
    return `${text} ${$t(one ? 'books_one' : 'books_other')}`;
  });

  function authorLine(b: any): string {
    return (b.authors ?? []).join(', ');
  }
</script>

<svelte:window onscroll={onScroll} />

<section class="browse">
  <div class="toolbar">
    <select bind:value={() => browse.library, changeLibrary} aria-label={$t('libraries')}>
      {#each libraries as lib (lib.id)}
        <option value={lib.id}>{lib.name}</option>
      {/each}
    </select>
    <button class="new-lib" onclick={() => (showNewLibrary = true)} title={$t('new_library')}>
      ＋ {$t('new_library')}
    </button>
    {#if canWrite}
      <button onclick={() => (showAddBook = true)} title={$t('add_book')}>
        ＋ {$t('add_book')}
      </button>
      <button onclick={() => (showTrash = true)}>🗑 {$t('trash')}</button>
    {/if}
    {#if currentRole === 'admin'}
      <button onclick={() => (showImport = true)} title={$t('import_calibre')}>
        ⇪ {$t('import')}
      </button>
      <button onclick={() => (showExport = true)} title={$t('export_calibre')}>
        ⇩ {$t('export')}
      </button>
      <button onclick={() => (showIndex = true)}>{$t('index')}</button>
      <button onclick={() => (showAudit = true)}>{$t('audit')}</button>
      <button onclick={() => (showMembers = true)} title={$t('share_library')}>
        ⚇ {$t('share_access')}
      </button>
    {/if}

    <input class="search" type="search" placeholder={$t('search')} bind:value={q} oninput={onSearch} />
    <button
      class={filterCount ? 'active' : ''}
      onclick={() => (browse.showFilters = !browse.showFilters)}
      aria-expanded={browse.showFilters}
    >
      {$t('filters')}{filterCount ? ` (${filterCount})` : ''}
    </button>
    {#if !q.trim()}
      <span class="sort">
        <select bind:value={browse.sort} onchange={changeSort} aria-label={$t('sort')}>
          {#each sorts as sort (sort)}<option value={sort}>{$t(`sort_${sort}`)}</option>{/each}
        </select>
        <button
          onclick={() => (browse.descending = !browse.descending)}
          title={$t(browse.descending ? 'descending' : 'ascending')}
          aria-label={$t(browse.descending ? 'descending' : 'ascending')}
        >
          {browse.descending ? '↓' : '↑'}
        </button>
      </span>

      <div class="modes">
        {#each modes as m (m)}
          <button class={browse.mode === m ? 'active' : ''} onclick={() => (browse.mode = m)}>
            {$t('view_' + m)}
          </button>
        {/each}
      </div>
    {/if}
  </div>

  {#if browse.showFilters && browse.library}
    <BookFilters libraryId={browse.library} />
  {/if}

  {#if error}<p class="error">{error}</p>{/if}

  {#if !q.trim() && !filterCount && recommended.length > 0}
    <h3 class="section">{$t('for_you')}</h3>
    <div class="books books--carousel">
      {#each recommended as b (b.id)}
        <button class="card" onclick={() => onOpen(b.id)}>
          <Cover bookId={b.id} hasCover={b.has_cover} alt={b.title} />
          <div class="card__meta">
            <span class="card__title">{b.title}</span>
            <span class="card__authors">{authorLine(b)}</span>
          </div>
        </button>
      {/each}
    </div>
  {/if}

  {#if books || shownQuery}
    <p class="count muted">
      <span role="status">{counted}</span>
      {#if filterCount}
        <button onclick={() => (browse.filters = noFilters())}>{$t('clear_filters')}</button>
      {/if}
    </p>
  {/if}

  <!-- Books stay on screen while others are being looked for. -->
  <div class={loading ? 'outdated' : ''} aria-busy={loading}>
    {#if shownQuery}
      {#if meaningFailed}<p class="muted">{$t('meaning_failed')}</p>{/if}
      {#if results.length === 0}
        {#if !loading}<p class="muted">{$t('no_results')}</p>{/if}
      {:else}
        <SearchResults {results} {onOpen} {onRead} />
      {/if}
    {:else if books?.total}
      {#if books.error}<p class="error" role="alert">{$explain(books.error)}</p>{/if}
      <BookList {books} {onOpen} />
    {:else if books}
      <p class="muted">{$t(filterCount ? 'no_match' : 'no_books')}</p>
    {:else if loading}
      <p class="muted">{$t('loading')}</p>
    {:else if libraries.length === 0 && !error}
      <p class="muted">{$t('no_libraries')}</p>
    {/if}
  </div>
</section>

{#if showNewLibrary}
  <NewLibraryDialog onClose={() => (showNewLibrary = false)} onCreated={onLibraryCreated} />
{/if}

{#if showImport && browse.library}
  <ImportCalibreDialog
    libraryId={browse.library}
    {serverPaths}
    onClose={() => (showImport = false)}
    onImported={onImported}
  />
{/if}

{#if showExport && browse.library}
  <ExportCalibreDialog libraryId={browse.library} onClose={() => (showExport = false)} />
{/if}

{#if showAddBook && browse.library}
  <AddBookDialog
    libraryId={browse.library}
    onClose={() => (showAddBook = false)}
    onUploaded={onImported}
  />
{/if}

{#if showIndex && browse.library}
  <IndexDialog libraryId={browse.library} onClose={() => (showIndex = false)} />
{/if}

{#if showAudit && browse.library}
  <Modal title={$t('audit')} onClose={() => (showAudit = false)} wide>
    <AuditLog libraryId={browse.library} />
  </Modal>
{/if}

{#if showMembers && currentRole === 'admin'}
  <Modal title={$t('share_library')} onClose={() => (showMembers = false)} wide>
    <LibraryMembers libraryId={browse.library} onChanged={loadLibraries} />
  </Modal>
{/if}

{#if showTrash && browse.library}
  <TrashDialog
    libraryId={browse.library}
    canPurge={currentRole === 'admin'}
    onClose={() => (showTrash = false)}
    onRestored={onImported}
  />
{/if}

<style>
  .outdated {
    opacity: 0.6;
  }
  .sort {
    display: inline-flex;
    gap: var(--space-1);
  }
  .count {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin: 0 0 var(--space-3);
  }
</style>
