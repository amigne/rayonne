<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { api } from '../lib/api';
  import {
    browse,
    countFilters,
    currentDisplay,
    filterParams,
    noFilters,
    place,
    restoreDisplay,
    sortBy,
    sorts,
    type Catalogue,
    type Library,
    type ViewMode,
  } from '../lib/browse.svelte';
  import { BookPages } from '../lib/books.svelte';
  import { countBooks, explain, locale, t } from '../lib/i18n';
  import type { Passage, SearchResult } from '../lib/search';
  import BookFilters from './BookFilters.svelte';
  import BookList from './BookList.svelte';
  import Cover from './Cover.svelte';
  import CoverFlow from './CoverFlow.svelte';
  import DisplayOptions from './DisplayOptions.svelte';
  import LibraryPicker from './LibraryPicker.svelte';
  import ViewPicker from './ViewPicker.svelte';
  import SearchResults from './SearchResults.svelte';
  import NewLibraryDialog from './NewLibraryDialog.svelte';
  import ExportCalibreDialog from './ExportCalibreDialog.svelte';
  import ImportCalibreDialog from './ImportCalibreDialog.svelte';
  import AddBookDialog from './AddBookDialog.svelte';
  import AuditLog from './AuditLog.svelte';
  import BatchDialog from './BatchDialog.svelte';
  import IndexDialog from './IndexDialog.svelte';
  import LibraryMembers from './LibraryMembers.svelte';
  import Modal from './Modal.svelte';
  import NamesDialog from './NamesDialog.svelte';
  import ReviewDialog from './ReviewDialog.svelte';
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

  let libraries = $state.raw<Library[]>([]);
  let catalogues = $state.raw<Catalogue[]>([]);
  let librariesLoaded = $state(false);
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
  let showBatch = $state(false);
  let showReview = $state(false);
  let showNames = $state(false);
  let showMembers = $state(false);

  /** The only library on screen, or '': what follows is about one at a time. */
  const library = $derived(browse.libraries.length === 1 ? browse.libraries[0] : '');
  // The user's role in this library: writers add books, admins import.
  const currentRole = $derived(libraries.find((l) => l.id === library)?.role);
  /** Where each book comes from, when several libraries are on screen. */
  const origins = $derived(library ? null : new Map(libraries.map((l) => [l.id, l.name])));
  const canWrite = $derived(currentRole === 'read_write' || currentRole === 'admin');

  /** Books with proposals to review. */
  let toReview = $state(0);
  async function countReviews(id: string): Promise<void> {
    const found = await api.batches(id).catch(() => null);
    if (id === library) toReview = found?.ready ?? 0;
  }
  $effect(() => {
    toReview = 0;
    if (canWrite) void countReviews(library);
  });

  /** The books that the user chooses, if they do. */
  let selected = $state.raw<SvelteSet<string> | null>(null);
  $effect(() => {
    void library;
    selected = null;
  });
  function choose(id: string): void {
    if (!selected?.delete(id)) selected?.add(id);
  }

  async function onLibraryCreated(lib: { id: string }): Promise<void> {
    showNewLibrary = false;
    await loadLibraries();
    if (lib?.id) chooseLibraries([lib.id], '');
  }

  async function onImported(): Promise<void> {
    await loadBooks();
    await loadRecommendations(library);
  }

  const modes: ViewMode[] = ['list', 'grid', 'shelves', 'carousel'];

  /** Loads the libraries, then shows `catalogue` or what was on screen. */
  async function loadLibraries(catalogue = browse.catalogue): Promise<void> {
    try {
      const [mine, saved, remembered] = await Promise.all([
        api.libraries(),
        api.catalogues(),
        // Only asked once; without an answer, the usual display will do.
        browse.savedDisplay ? null : api.display().catch(() => ({ display: null })),
      ]);
      if (remembered) restoreDisplay(remembered.display);
      libraries = mine.libraries ?? [];
      serverPaths = mine.server_paths ?? false;
      catalogues = saved.catalogues;
      librariesLoaded = true;
    } catch (e) {
      error = $explain(e);
      return;
    }
    // Some may have been withdrawn or changed since.
    const all = libraries.map((l) => l.id);
    const known = catalogues.find((c) => c.id === catalogue);
    if (known || catalogue === 'all') {
      chooseLibraries(known?.libraries ?? all, catalogue);
    } else {
      const left = browse.libraries.filter((id) => all.includes(id));
      chooseLibraries(left.length ? left : all.slice(0, 1), '');
    }
  }

  function chooseLibraries(ids: string[], catalogue: string): void {
    browse.catalogue = catalogue;
    const chosen = libraries.map((l) => l.id).filter((id) => ids.includes(id));
    if (chosen.join() !== browse.libraries.join()) browse.libraries = chosen;
  }

  /** Everything that decides which books are shown, and in which order. */
  const request = $derived({
    libraries: browse.libraries,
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
    const { libraries, query, filters, order } = request;
    const number = ++lastRequest;
    if (!libraries.length) {
      loading = false;
      return;
    }
    loading = true;
    error = '';
    try {
      if (query) {
        const r = await api.search(libraries, query, filters, BEST);
        if (number !== lastRequest) return;
        results = r.results;
        meaningFailed = r.meaning === 'failed';
      } else {
        const next = new BookPages(libraries, [...filters, ...order]);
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

  async function loadRecommendations(id: string): Promise<void> {
    if (!id) return;
    const found = await api.recommendations(id).catch(() => null);
    if (id === library) browse.recommended = { library, books: found?.results ?? [] };
  }
  const recommended = $derived(
    browse.recommended.library === library ? browse.recommended.books : [],
  );

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function onSearch(): void {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => (browse.query = q.trim()), 300);
  }
  onDestroy(() => clearTimeout(searchTimer));

  $effect(() => {
    untrack(loadLibraries);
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
    loadRecommendations(library);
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

  // Remembers the display, once the user is done with changing it.
  const display = $derived(JSON.stringify(currentDisplay()));
  function saveDisplay(): void {
    const now = display;
    if (!browse.savedDisplay || now === browse.savedDisplay) return;
    api.saveDisplay(now).then(
      () => (browse.savedDisplay = now),
      () => {}, // It will be with the next change.
    );
  }
  $effect(() => {
    void display;
    const timer = setTimeout(saveDisplay, 500);
    return () => clearTimeout(timer);
  });

  /** "1 book", "50,000 books". */
  const counted = $derived.by(() => {
    const number = shownQuery ? results.length : (books?.total ?? 0);
    if (shownQuery && number === BEST) {
      return `${new Intl.NumberFormat($locale).format(number)} ${$t('best_results')}`;
    }
    return $countBooks(number);
  });

  function authorLine(b: any): string {
    return (b.authors ?? []).join(', ');
  }
</script>

<svelte:window onscroll={onScroll} onpagehide={saveDisplay} />

<section class="browse">
  <div class="toolbar">
    <LibraryPicker {libraries} {catalogues} onChoose={chooseLibraries} onSaved={loadLibraries} />
    <button class="new-lib" onclick={() => (showNewLibrary = true)} title={$t('new_library')}>
      ＋ {$t('new_library')}
    </button>
    {#if canWrite}
      <button onclick={() => (showAddBook = true)} title={$t('add_book')}>
        ＋ {$t('add_book')}
      </button>
      <button onclick={() => (showTrash = true)}>🗑 {$t('trash')}</button>
      <button onclick={() => (showBatch = true)}>
        ✨ {$t('batch')}{toReview ? ` (${toReview})` : ''}
      </button>
      <button onclick={() => (showNames = true)}>{$t('names')}</button>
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
    <ViewPicker onShow={() => (q = browse.query = '')} />
    {#if !q.trim()}
      <span class="sort">
        <select bind:value={() => browse.sort, sortBy} aria-label={$t('sort')}>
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
      <DisplayOptions />
    {/if}
  </div>

  {#if browse.showFilters && browse.libraries.length}
    <BookFilters libraries={browse.libraries} />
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

  {#if browse.libraries.length && (books || shownQuery)}
    <p class="count muted">
      <span role="status">{counted}</span>
      {#if filterCount}
        <button onclick={() => (browse.filters = noFilters())}>{$t('clear_filters')}</button>
      {/if}
      {#if canWrite && !shownQuery && browse.mode !== 'carousel'}
        {#if selected}
          <span role="status">{$t('selected')} {$countBooks(selected.size)}</span>
          <button disabled={!selected.size} onclick={() => (showBatch = true)}>
            ✨ {$t('batch')}
          </button>
          <button onclick={() => (selected = null)}>{$t('cancel')}</button>
        {:else}
          <button onclick={() => (selected = new SvelteSet())}>{$t('select_books')}</button>
        {/if}
      {/if}
    </p>
  {/if}

  <!-- Books stay on screen while others are being looked for. -->
  <div class={loading ? 'outdated' : ''} aria-busy={loading}>
    {#if librariesLoaded && !browse.libraries.length}
      <p class="muted">{$t(libraries.length ? 'catalogue_empty' : 'no_libraries')}</p>
    {:else if shownQuery}
      {#if meaningFailed}<p class="muted">{$t('meaning_failed')}</p>{/if}
      {#if results.length === 0}
        {#if !loading}<p class="muted">{$t('no_results')}</p>{/if}
      {:else}
        <SearchResults {results} {origins} {onOpen} {onRead} />
      {/if}
    {:else if books?.total}
      {#if books.error}<p class="error" role="alert">{$explain(books.error)}</p>{/if}
      {#if browse.mode === 'carousel'}
        <CoverFlow {books} {origins} {onOpen} />
      {:else}
        <BookList {books} {origins} {selected} onOpen={selected ? choose : onOpen} />
      {/if}
    {:else if books}
      <p class="muted">{$t(filterCount ? 'no_match' : 'no_books')}</p>
    {:else if loading}
      <p class="muted">{$t('loading')}</p>
    {/if}
  </div>
</section>

{#if showNewLibrary}
  <NewLibraryDialog onClose={() => (showNewLibrary = false)} onCreated={onLibraryCreated} />
{/if}

{#if showImport && library}
  <ImportCalibreDialog
    libraryId={library}
    {serverPaths}
    onClose={() => (showImport = false)}
    onImported={onImported}
  />
{/if}

{#if showExport && library}
  <ExportCalibreDialog libraryId={library} onClose={() => (showExport = false)} />
{/if}

{#if showAddBook && library}
  <AddBookDialog
    libraryId={library}
    onClose={() => (showAddBook = false)}
    onUploaded={onImported}
  />
{/if}

{#if showBatch && library}
  <BatchDialog
    libraryId={library}
    filters={request.filters}
    chosen={shownQuery ? results.map((r) => r.id) : selected?.size ? [...selected] : null}
    onReview={() => {
      showBatch = false;
      showReview = true;
    }}
    onClose={() => {
      showBatch = false;
      void countReviews(library);
    }}
  />
{/if}

{#if showReview && library}
  <ReviewDialog
    libraryId={library}
    onClose={() => {
      showReview = false;
      void countReviews(library);
      void loadBooks();
    }}
  />
{/if}

{#if showNames && library}
  <NamesDialog
    libraryId={library}
    onChanged={loadBooks}
    onClose={() => (showNames = false)}
  />
{/if}

{#if showIndex && library}
  <IndexDialog libraryId={library} onClose={() => (showIndex = false)} />
{/if}

{#if showAudit && library}
  <Modal title={$t('audit')} onClose={() => (showAudit = false)} wide>
    <AuditLog libraryId={library} />
  </Modal>
{/if}

{#if showMembers && currentRole === 'admin'}
  <Modal title={$t('share_library')} onClose={() => (showMembers = false)} wide>
    <LibraryMembers libraryId={library} onChanged={() => loadLibraries()} />
  </Modal>
{/if}

{#if showTrash && library}
  <TrashDialog
    libraryId={library}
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
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    margin: 0 0 var(--space-3);
  }
</style>
