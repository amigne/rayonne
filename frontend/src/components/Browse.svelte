<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from '../lib/api';
  import { t } from '../lib/i18n';
  import { lastSearch, type Passage, type SearchResult } from '../lib/search';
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

  type ViewMode = 'list' | 'grid' | 'shelves' | 'carousel';

  let libraries = $state<any[]>([]);
  let currentLib = $state(lastSearch.library);
  let books = $state<any[]>([]);
  let results = $state<SearchResult[]>([]);
  let meaningFailed = $state(false);
  let recommended = $state<any[]>([]);
  let q = $state(lastSearch.query);
  let sort = $state('title');
  let mode = $state<ViewMode>('grid');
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
  const currentRole = $derived(libraries.find((l) => l.id === currentLib)?.role);
  const canWrite = $derived(currentRole === 'read_write' || currentRole === 'admin');

  async function onLibraryCreated(lib: { id: string }): Promise<void> {
    showNewLibrary = false;
    await loadLibraries();
    if (lib?.id) currentLib = lib.id;
  }

  async function onImported(): Promise<void> {
    await loadBooks(currentLib, sort);
    await loadRecommendations(currentLib);
  }

  const spineColors = ['#6d4c41', '#455a64', '#5d4037', '#37474f', '#4e342e', '#263238', '#795548'];
  const modes: ViewMode[] = ['list', 'grid', 'shelves', 'carousel'];

  async function loadLibraries(): Promise<void> {
    try {
      const r = await api.libraries();
      libraries = r.libraries ?? [];
      serverPaths = r.server_paths ?? false;
      // The first one, also when access to the current one was given up.
      if (!libraries.some((l) => l.id === currentLib)) currentLib = libraries[0]?.id ?? '';
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  // Answers may arrive out of order while the user is typing.
  let lastRequest = 0;
  /** Search text of the results on screen. */
  let shownQuery = $state('');

  /** Shows the books of a library, or those that match the search text. */
  async function loadBooks(lib: string, s: string): Promise<void> {
    if (!lib) return;
    const query = q.trim();
    lastSearch.library = lib;
    lastSearch.query = query;
    const request = ++lastRequest;
    loading = true;
    error = '';
    try {
      if (query) {
        const r = await api.search(lib, query);
        if (request === lastRequest) {
          results = r.results;
          meaningFailed = r.meaning === 'failed';
          shownQuery = query;
        }
      } else {
        const r = await api.books(lib, { limit: '200', sort: s });
        if (request === lastRequest) {
          books = r.books ?? [];
          shownQuery = '';
        }
      }
    } catch (e) {
      if (request === lastRequest) error = e instanceof Error ? e.message : $t('error_generic');
    }
    if (request === lastRequest) loading = false;
  }

  async function loadRecommendations(lib: string): Promise<void> {
    recommended = [];
    if (!lib) return;
    try {
      const r = await api.recommendations(lib);
      recommended = r.results ?? [];
    } catch {
      recommended = [];
    }
  }

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function onSearch(): void {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => loadBooks(currentLib, sort), 300);
  }

  $effect(() => {
    loadLibraries();
  });
  $effect(() => {
    const lib = currentLib;
    const s = sort;
    // Typing in the search box must not count as a change of library.
    untrack(() => {
      loadBooks(lib, s);
      loadRecommendations(lib);
    });
  });

  function authorLine(b: any): string {
    return (b.authors ?? []).join(', ');
  }
</script>

<section class="browse">
  <div class="toolbar">
    <select bind:value={currentLib} aria-label={$t('libraries')}>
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
    {#if !q.trim()}
      <select bind:value={sort} aria-label={$t('sort')}>
        <option value="title">{$t('sort_title')}</option>
        <option value="recent">{$t('sort_recent')}</option>
        <option value="series">{$t('sort_series')}</option>
      </select>

      <div class="modes">
        {#each modes as m (m)}
          <button class={mode === m ? 'active' : ''} onclick={() => (mode = m)}>{$t('view_' + m)}</button>
        {/each}
      </div>
    {/if}

  </div>

  {#if error}<p class="error">{error}</p>{/if}

  {#if !q.trim() && recommended.length > 0}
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

  {#if loading && !(q.trim() && shownQuery)}
    <p class="muted">{$t('loading')}</p>
  {:else if libraries.length === 0}
    <p class="muted">{$t('no_libraries')}</p>
  {:else if q.trim() && shownQuery}
    <!-- Results stay on screen while others are being looked for. -->
    <div class={loading ? 'outdated' : ''} aria-busy={loading}>
      {#if meaningFailed}<p class="muted">{$t('meaning_failed')}</p>{/if}
      {#if results.length === 0}
        {#if !loading}<p class="muted">{$t('no_results')}</p>{/if}
      {:else}
        <SearchResults {results} {onOpen} {onRead} />
      {/if}
    </div>
  {:else if books.length === 0}
    <p class="muted">{$t('no_books')}</p>
  {:else if mode === 'shelves'}
    <div class="shelf">
      {#each books as b, i (b.id)}
        <button
          class="spine"
          style="background:{spineColors[i % spineColors.length]}; height:{150 + ((b.title.length * 7) % 90)}px"
          onclick={() => onOpen(b.id)}
          title={b.title}
        >
          <span>{b.title}</span>
        </button>
      {/each}
    </div>
  {:else}
    <div class="books books--{mode}">
      {#each books as b (b.id)}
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
</section>

{#if showNewLibrary}
  <NewLibraryDialog onClose={() => (showNewLibrary = false)} onCreated={onLibraryCreated} />
{/if}

{#if showImport && currentLib}
  <ImportCalibreDialog
    libraryId={currentLib}
    {serverPaths}
    onClose={() => (showImport = false)}
    onImported={onImported}
  />
{/if}

{#if showExport && currentLib}
  <ExportCalibreDialog libraryId={currentLib} onClose={() => (showExport = false)} />
{/if}

{#if showAddBook && currentLib}
  <AddBookDialog
    libraryId={currentLib}
    onClose={() => (showAddBook = false)}
    onUploaded={onImported}
  />
{/if}

{#if showIndex && currentLib}
  <IndexDialog libraryId={currentLib} onClose={() => (showIndex = false)} />
{/if}

{#if showAudit && currentLib}
  <Modal title={$t('audit')} onClose={() => (showAudit = false)} wide>
    <AuditLog libraryId={currentLib} />
  </Modal>
{/if}

{#if showMembers && currentRole === 'admin'}
  <Modal title={$t('share_library')} onClose={() => (showMembers = false)} wide>
    <LibraryMembers libraryId={currentLib} onChanged={loadLibraries} />
  </Modal>
{/if}

{#if showTrash && currentLib}
  <TrashDialog
    libraryId={currentLib}
    canPurge={currentRole === 'admin'}
    onClose={() => (showTrash = false)}
    onRestored={onImported}
  />
{/if}

<style>
  .outdated {
    opacity: 0.6;
  }
</style>
