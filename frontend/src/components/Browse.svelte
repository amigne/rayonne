<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { api, type ImportView, type User } from '../lib/api';
  import {
    browse,
    choosePublications,
    countFilters,
    currentDisplay,
    filterParams,
    noFilters,
    place,
    restoreDisplay,
    sortBy,
    sorts,
    type Catalogue,
    type DocumentType,
    type Library,
    type ViewMode,
  } from '../lib/browse.svelte';
  import { BookPages } from '../lib/books.svelte';
  import { held, MAX_CHOSEN, swallowClick } from '../lib/choosing';
  import { dialogs } from '../lib/dialogs.svelte';
  import { dropped, hasFiles, type Dropped } from '../lib/drop';
  import { hidden } from '../lib/hidden.svelte';
  import { choiceShown, keepChoice, keepTab, recalledChoice, takeSought } from '../lib/kept';
  import { countBooks, explain, fill, locale, shownTitle, t } from '../lib/i18n';
  import { moves, writes, type Many, type Moving } from '../lib/moves.svelte';
  import { notices } from '../lib/notices.svelte';
  import type { Destination, SearchResult } from '../lib/search';
  import { Upload } from '../lib/upload.svelte';
  import ScansDialog from './ScansDialog.svelte';
  import ThemeToggle from './ThemeToggle.svelte';
  import AccountMenu from './AccountMenu.svelte';
  import Footer from './Footer.svelte';
  import BookFilters from './BookFilters.svelte';
  import BookList from './BookList.svelte';
  import CoverFlow from './CoverFlow.svelte';
  import DisplayOptions from './DisplayOptions.svelte';
  import ViewPicker from './ViewPicker.svelte';
  import SearchResults from './SearchResults.svelte';
  import CatalogueDialog from './CatalogueDialog.svelte';
  import NewLibraryDialog from './NewLibraryDialog.svelte';
  import CleaningDialog from './CleaningDialog.svelte';
  import CompletionDialog from './CompletionDialog.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import EditBooksDialog from './EditBooksDialog.svelte';
  import ExportCalibreDialog from './ExportCalibreDialog.svelte';
  import HideLibraryDialog from './HideLibraryDialog.svelte';
  import HideNow from './HideNow.svelte';
  import ImportCalibreDialog from './ImportCalibreDialog.svelte';
  import ImportReminder from './ImportReminder.svelte';
  import ImportStatus from './ImportStatus.svelte';
  import AddBookDialog from './AddBookDialog.svelte';
  import AuditLog from './AuditLog.svelte';
  import ChooseLibraryDialog from './ChooseLibraryDialog.svelte';
  import BatchDialog from './BatchDialog.svelte';
  import IndexDialog from './IndexDialog.svelte';
  import LibraryMembers from './LibraryMembers.svelte';
  import Menu, { type MenuItem } from './Menu.svelte';
  import ChipSelect from './ChipSelect.svelte';
  import Modal from './Modal.svelte';
  import NamesDialog from './NamesDialog.svelte';
  import Periods from './Periods.svelte';
  import Recommendations from './Recommendations.svelte';
  import ReviewDialog from './ReviewDialog.svelte';
  import TrashDialog from './TrashDialog.svelte';
  import TypeDialog from './TypeDialog.svelte';

  let {
    onOpen,
    onRead,
    user,
    onAdmin,
    onLogout,
    onPreferences,
    onShowHidden,
    covered = false,
  }: {
    onOpen: (bookId: string) => void;
    onRead: (bookId: string, format: string, at: Destination) => void;
    user: User;
    onAdmin: () => void;
    onLogout: () => void;
    onPreferences: () => void;
    onShowHidden: () => void;
    /** A record is open over the books. */
    covered?: boolean;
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
  /** The import that needs a new access. */
  let resuming = $state.raw<ImportView | null>(null);
  let importStatus = $state<ImportStatus>();
  let accessLeft = $state(false);
  let showExport = $state(false);
  let serverPaths = $state(false);
  let showAddBook = $state(false);
  let showTrash = $state(false);
  let showIndex = $state(false);
  let showCleaning = $state(false);
  let showCompletion = $state(false);
  let showScans = $state(false);
  let showConfirm = $state(false);
  let showAudit = $state(false);
  let showBatch = $state(false);
  let showType = $state(false);
  let showEdit = $state(false);
  let showReview = $state(false);
  let showNames = $state(false);
  let showMembers = $state(false);
  let showHide = $state(false);
  /** A change of the members is under way. */
  let sharing = $state(false);
  let bookFilters = $state<BookFilters>();
  let recommendations = $state<Recommendations>();
  let periods = $state<Periods>();
  /** Types of the documents of the libraries on screen. */
  let present = $state.raw<DocumentType[]>([]);

  /** The sidebar is narrowed to a rail, or slid over on a small screen. */
  let rail = $state(false);
  let navOpen = $state(false);

  /** The dialog that combines libraries into a catalogue, or edits one. */
  let catDialog = $state<'' | 'new' | 'edit'>('');
  let editing = $state<Catalogue | undefined>(undefined);

  /** The only library on screen, or '': what follows is about one at a time. */
  const library = $derived(browse.libraries.length === 1 ? browse.libraries[0] : '');
  // The user's role in this library: writers add books, admins import.
  const currentRole = $derived(libraries.find((l) => l.id === library)?.role);
  const names = $derived(new Map(libraries.map((l) => [l.id, l.name])));
  /** Where each book comes from, when several libraries are on screen. */
  const origins = $derived(library ? null : names);
  const writable = $derived(libraries.filter(writes));
  const canWrite = $derived(writable.some((l) => l.id === library));

  /** Someone who can correct some of these books sees which ones are to check. */
  const checking = $derived(writable.some((l) => browse.libraries.includes(l.id)));

  const shownCatalogue = $derived(catalogues.find((c) => c.id === browse.catalogue));

  /** Title of the page: the catalogue, the library, or the selection. */
  const title = $derived.by(() => {
    if (browse.catalogue === 'all') return $t('all_libraries');
    if (shownCatalogue) return shownCatalogue.name;
    if (library) return names.get(library) ?? $t('libraries');
    if (browse.libraries.length) return `${browse.libraries.length} ${$t('some_libraries')}`;
    return $t('libraries');
  });

  /** A stable colour for a library's dot, from its id. */
  function dot(id: string): string {
    let h = 0;
    for (let i = 0; i < id.length; i++) h = (h * 31 + id.charCodeAt(i)) % 360;
    return `hsl(${h} 42% 48%)`;
  }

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

  /** The books that the user chose. */
  const selected = new SvelteSet<string>();
  /** Clicks choose books instead of opening them. */
  let choosing = $state(false);
  function chooseNothing(): void {
    selected.clear();
    choosing = false;
  }
  $effect(() => {
    void library;
    untrack(chooseNothing);
    // It would show the members of another library.
    showMembers = false;
  });
  function choose(ids: string[], how: 'only' | 'add' | 'toggle', cut = false): void {
    if (how === 'only') selected.clear();
    for (const id of ids) {
      if (how === 'toggle' && selected.delete(id)) continue;
      if (selected.size < MAX_CHOSEN) selected.add(id);
      else cut ||= !selected.has(id);
    }
    if (!cut) return;
    const max = new Intl.NumberFormat($locale).format(MAX_CHOSEN);
    notices.add({ text: $fill($t('choose_limit'), { max }), error: false });
  }
  /** Forgets the books that the list no longer has. */
  async function forgetOthers(filters: [string, string][]): Promise<void> {
    const [of, before] = [library, [...selected]];
    if (!of || !before.length) return;
    try {
      const kept = new Set((await api.keptBooks(of, filters, before)).books);
      if (of !== library) return;
      for (const id of before) if (!kept.has(id)) selected.delete(id);
    } catch (e) {
      // Nothing may be done to books that nobody sees.
      selected.clear();
      error = $explain(e);
    }
  }

  async function onLibraryCreated(lib: { id: string }, isHere: boolean): Promise<void> {
    // Later, only the list changes, and not what is on screen.
    if (!isHere) return void loadLibraries();
    showNewLibrary = false;
    await loadLibraries();
    if (lib?.id) pick([lib.id], '');
  }

  /** Shows what changed in the books, at the same place in the list. */
  export async function refresh(): Promise<void> {
    if (canWrite) void countReviews(library);
    bookFilters?.refresh();
    periods?.refresh();
    await loadBooks();
    await recommendations?.load();
  }

  /** Shows all the issues of a newspaper or a magazine, in their order. */
  export function showPublication(name: string): void {
    clearTimeout(searchTimer);
    q = browse.query = '';
    browse.filters = noFilters();
    choosePublications([name]);
  }

  const modes: { mode: ViewMode; icon: string }[] = [
    { mode: 'grid', icon: 'M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z' },
    { mode: 'list', icon: 'M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01' },
    { mode: 'shelves', icon: 'M4 4v16M8 4v16M12 6v14M20 20L16 5l-3 .8L17 20z' },
    { mode: 'carousel', icon: 'M8 5h8v14H8zM4 8v8M20 8v8' },
  ];

  /** Loads the libraries, then shows `catalogue` or what was on screen. */
  async function loadLibraries(chosen?: string): Promise<void> {
    const wanted = recalledChoice() ?? browse;
    const catalogue = chosen ?? wanted.catalogue;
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
      const left = wanted.libraries.filter((id) => all.includes(id));
      // The filters, the search and the place were for what is no longer there.
      if (wanted.libraries.length && !left.length) {
        q = browse.query = '';
        browse.filters = noFilters();
        place.current = null;
      }
      chooseLibraries(left.length ? left : all.slice(0, 1), '');
    }
    choiceShown();
  }

  /** Hidden libraries came, or went. */
  export async function refreshLibraries(): Promise<void> {
    choice = null;
    await loadLibraries();
    await refresh();
  }
  async function stopHiding(id: string): Promise<void> {
    try {
      await hidden.remove(id);
    } catch (e) {
      error = $explain(e);
    }
  }

  function chooseLibraries(ids: string[], catalogue: string): void {
    browse.catalogue = catalogue;
    const chosen = libraries.map((l) => l.id).filter((id) => ids.includes(id));
    if (chosen.join() !== browse.libraries.join()) browse.libraries = chosen;
  }

  function startImport(): void {
    resuming = null;
    showImport = true;
  }

  /** Shows a library whose import goes on. */
  export function showLibrary(id: string): void {
    clearTimeout(searchTimer);
    q = browse.query = '';
    pick([id], '');
  }

  /** Picks from the sidebar, and closes it when it is slid over. */
  function pick(ids: string[], catalogue: string): void {
    chooseLibraries(ids, catalogue);
    navOpen = false;
  }

  function combineLibraries(): void {
    editing = undefined;
    catDialog = 'new';
  }
  function editCatalogue(c: Catalogue): void {
    editing = c;
    catDialog = 'edit';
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
  const requested = $derived(JSON.stringify(request));
  const filterCount = $derived(countFilters(browse.filters));

  // Answers may arrive out of order while the user is typing.
  let lastRequest = 0;
  /** Search text of the results on screen. */
  let shownQuery = $state('');
  /** What the list on screen answers to. */
  let answered = $state('');
  /** The list, unless it is still that of other filters. */
  const current = $derived(answered === requested ? books : null);

  /** Shows the books of a library, or those that match the search text. */
  async function loadBooks(): Promise<void> {
    const asked = requested;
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
        const at = place.current;
        const sought = takeSought();
        // Someone at the start of the list stays there, whatever was added.
        const start = at && sought && at.index ? await next.locate(sought, at.index) : at?.index;
        await next.load(start ?? 0, start ?? 0);
        if (number !== lastRequest) return;
        if (next.error) throw next.error;
        if (at && start !== undefined) at.index = start;
        books = next;
        answered = asked;
        void forgetOthers(filters);
      }
      shownQuery = query;
    } catch (e) {
      if (number === lastRequest) error = $explain(e);
    }
    if (number === lastRequest) loading = false;
  }

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function onSearch(): void {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => (browse.query = q.trim()), 300);
  }
  let gone = false;
  onDestroy(() => {
    clearTimeout(searchTimer);
    gone = true;
  });

  /** Where files are dragged: `main`, `all`, or the id of a library or a catalogue. */
  let over = $state('');
  /** Files that wait for the choice of one of these libraries. */
  let choice = $state.raw<{ libraries: Library[]; files: Dropped } | null>(null);

  /** The libraries of a target, and those that can receive books. */
  function target(id: string): { name: string; one: boolean; into: Library[] } {
    const catalogue = catalogues.find((c) => c.id === id);
    const all = libraries.map((l) => l.id);
    const ids =
      id === 'main' ? browse.libraries : id === 'all' ? all : (catalogue?.libraries ?? [id]);
    const into = writable.filter((l) => ids.includes(l.id));
    const label = id === 'main' ? title : id === 'all' ? $t('all_libraries') : catalogue?.name;
    return { name: label ?? names.get(id) ?? '', one: ids.length === 1, into };
  }
  const hint = $derived.by(() => {
    if (!over) return null;
    const { name, into } = target(over);
    const allowed = into.length > 0;
    return { allowed, text: $fill($t(allowed ? 'drop_into' : 'drop_refused'), { name }) };
  });
  const dropClass = (id: string): string =>
    over === id && hint ? (hint.allowed ? 'drop' : 'no-drop') : '';

  const targetAt = (e: DragEvent): string =>
    (hasFiles(e) &&
      e.target instanceof Element &&
      e.target.closest<HTMLElement>('[data-drop]')?.dataset.drop) ||
    '';
  function onDragOver(e: DragEvent): void {
    over = targetAt(e);
    if (!over) return;
    // Also when it is refused, so that dropping tells why.
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
  }
  function onDrop(e: DragEvent): void {
    const id = targetAt(e);
    over = '';
    if (!id) return;
    e.preventDefault();
    const files = dropped(e.dataTransfer);
    if (!files.files.length && !files.folders.length) return;
    const { name, one, into } = target(id);
    if (!into.length) {
      notices.add({ text: $fill($t('drop_refused'), { name }), error: true });
    } else if (one) {
      void addTo(into[0], files);
    } else {
      choice = { libraries: into, files };
    }
  }

  /** A book held with the mouse, to be put in another library. */
  let carried = $state.raw<{ what: Moving | Many; x: number; y: number } | null>(null);
  let grabbed: { what: Moving | Many; x: number; y: number } | null = null;
  /** The library under it, if it accepts the book. */
  let goal = $state.raw<Library | null>(null);
  const accepts = (id: string): boolean =>
    id !== carried?.what.library_id && writable.some((l) => l.id === id);

  function onGrab(e: PointerEvent): void {
    // The carousel turns with this gesture.
    if (e.pointerType !== 'mouse' || e.button !== 0) return;
    const place = e.target instanceof Element && e.target.closest<HTMLElement>('[data-carry]');
    // Elsewhere in a line, the mouse draws a rectangle.
    const carry = canSelect ? held(e) : place && place.dataset.carry;
    const book = carry ? books?.find(carry) : undefined;
    if (!book || !writable.some((l) => l.id === book.library_id)) return;
    const { id, library_id } = book;
    // All those chosen come with it, if it is one of them.
    const what =
      canSelect && selected.size > 1 && selected.has(id)
        ? { books: [...selected], library_id }
        : { id, library_id, title: $shownTitle(book) };
    grabbed = { what, x: e.clientX, y: e.clientY };
  }
  function onCarry(e: PointerEvent): void {
    if (!grabbed) return;
    const [x, y] = [e.clientX, e.clientY];
    if (!carried && Math.hypot(x - grabbed.x, y - grabbed.y) < 8) return;
    carried = { what: grabbed.what, x, y };
    const under = e.target instanceof Element && e.target.closest<HTMLElement>('[data-drop]');
    const id = (under && under.dataset.drop) || '';
    goal = accepts(id) ? (libraries.find((l) => l.id === id) ?? null) : null;
  }
  function letGo(): void {
    grabbed = carried = goal = null;
  }
  function onRelease(): void {
    const [taken, to] = [carried, goal];
    letGo();
    if (!taken) return;
    swallowClick();
    if (to) void moves.move(taken.what, to);
  }
  /** What the pointer holds, and where it would go. */
  function carriedText(what: Moving | Many): string {
    if ('books' in what) {
      const count = $countBooks(what.books.length);
      return goal ? $fill($t('move_here_many'), { books: count, name: goal.name }) : count;
    }
    return goal ? $fill($t('move_here'), { title: what.title, name: goal.name }) : what.title;
  }

  async function addTo(to: Library, files: Dropped): Promise<void> {
    choice = null;
    const upload = new Upload();
    const sent = upload.send(to.id, files);
    const notice = { text: $fill($t('upload_to'), { name: to.name }), error: false, upload };
    const shown = notices.add(notice);
    const changed = await sent;
    // The message may have been closed; what failed still matters.
    if (upload.failed && !notices.change(shown, {}) && !notices.isCleared(shown)) {
      notices.add(notice);
    }
    if (changed && !gone && browse.libraries.includes(to.id)) await refresh();
  }

  $effect(() => {
    untrack(loadLibraries);
  });
  // The place in the list is kept until something else is asked for.
  let asked = '';
  let placed = false;
  $effect(() => {
    const now = requested;
    if (now === asked) return;
    if (placed) place.current = null;
    // Until the libraries are known, there is no list to have a place in.
    placed ||= browse.libraries.length > 0;
    asked = now;
    untrack(loadBooks);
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

  // Remembers the libraries that the user chooses, not those that the page starts with.
  let known = '';
  $effect(() => {
    if (!librariesLoaded) return;
    const { libraries, catalogue } = browse;
    const now = JSON.stringify([libraries, catalogue]);
    if (known && now !== known) keepChoice({ libraries, catalogue });
    known = now;
  });
  /** Remembers what is on screen: the page may be about to go. */
  function keep(): void {
    // Until then, what was kept is still to be shown.
    if (!librariesLoaded || recalledChoice()) return;
    keepTab(place.current && current ? current.get(place.current.index)?.id : undefined);
  }
  onDestroy(keep);
  // The browser would go back to a place in pixels, before the books are there.
  $effect(() => {
    history.scrollRestoration = 'manual';
    return () => (history.scrollRestoration = 'auto');
  });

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

  /** The books that a change of many of them is about, if not all those of the filters. */
  const canSelect = $derived(canWrite && !shownQuery && browse.mode !== 'carousel');
  const chosen = $derived(
    // A choice that is not on screen does not count.
    shownQuery ? results.map((r) => r.id) : canSelect && selected.size ? [...selected] : null,
  );
  /** Those that the open dialog is about. The choice can change below it, and even become empty,
   *  which would mean all the books. */
  let about = $state.raw<string[] | null>(null);
  function ask(open: () => void): void {
    about = chosen;
    open();
  }
  const isChoosing = $derived(canSelect && (choosing || selected.size > 0));
  let bookList = $state<BookList>();
  let chosenMenu = $state<Menu>();
  let choiceBar = $state<HTMLElement>();
  // The focus does not stay on a bar that goes away.
  let inBar = false;
  $effect.pre(() => {
    void isChoosing;
    inBar = !!choiceBar?.contains(document.activeElement);
  });
  $effect(() => {
    if (!isChoosing && inBar && !dialogs.any) untrack(() => bookList?.focus());
  });

  const many = (): Many => ({ books: [...selected], library_id: library });
  /** What the user may do with the books chosen. */
  const chosenItems = $derived<MenuItem[]>([
    { label: $t('move_to'), run: () => moves.choose(many()) },
    { label: $t('move_to_trash'), run: () => void moves.trash(many()) },
    { label: $t('edit_metadata'), run: () => ask(() => (showEdit = true)) },
    { label: $t('batch'), run: () => ask(() => (showBatch = true)) },
    { label: $t('change_type'), run: () => ask(() => (showType = true)) },
    { label: $t('check_confirm'), run: () => ask(() => (showConfirm = true)) },
    ...(currentRole === 'admin'
      ? [
          { label: $t('completion'), run: () => ask(() => (showCompletion = true)) },
          { label: $t('scans'), run: () => ask(() => (showScans = true)) },
          { label: $t('cleaning'), run: () => ask(() => (showCleaning = true)) },
        ]
      : []),
  ]);
  /** Keys for the books chosen, from the list, the bar or the page itself. */
  function onChosenKey(e: KeyboardEvent): void {
    if (e.defaultPrevented || !isChoosing || dialogs.any || covered) return;
    if (!(e.target instanceof Element)) return;
    if (e.target !== document.body && !e.target.closest('.booklist, .choice')) return;
    const isMenu = e.key === 'ContextMenu' || (e.key === 'F10' && e.shiftKey);
    if (e.key === 'Escape') chooseNothing();
    else if (!selected.size) return;
    else if (e.key === 'Delete') void moves.trash(many());
    else if (isMenu) chosenMenu?.show();
    else return;
    e.preventDefault();
  }

  /** What the user may do with the library as a whole. */
  const manageItems = $derived<MenuItem[]>([
    // The pencil of the sidebar has no room when it is collapsed.
    ...(shownCatalogue
      ? [{ label: $t('edit_catalogue'), run: () => editCatalogue(shownCatalogue) }]
      : []),
    ...(canSelect && books?.total && !choosing
      ? [{ label: $t('select_books'), run: () => (choosing = true) }]
      : []),
    ...(canWrite
      ? [
          {
            label: $t('batch') + (toReview ? ` (${toReview})` : ''),
            run: () => ask(() => (showBatch = true)),
          },
          ...(chosen?.length || current?.total
            ? [{ label: $t('change_type'), run: () => ask(() => (showType = true)) }]
            : []),
          { label: $t('names'), run: () => (showNames = true) },
          ...(!shownQuery && current?.toCheck
            ? [{ label: $t('check_all'), run: () => ask(() => (showConfirm = true)) }]
            : []),
        ]
      : []),
    ...(currentRole === 'admin'
      ? [
          { label: $t('share_access'), run: () => (showMembers = true) },
          { label: $t('export'), run: () => (showExport = true) },
          { label: $t('index'), run: () => (showIndex = true) },
          { label: $t('scans'), run: () => ask(() => (showScans = true)) },
          { label: $t('completion'), run: () => ask(() => (showCompletion = true)) },
          { label: $t('cleaning'), run: () => ask(() => (showCleaning = true)) },
          { label: $t('audit'), run: () => (showAudit = true) },
        ]
      : []),
    ...(canWrite ? [{ label: $t('trash'), run: () => (showTrash = true) }] : []),
    // For their own account: no role is needed.
    ...(library
      ? [
          hidden.libraries.includes(library)
            ? { label: $t('hidden_stop'), run: () => void stopHiding(library) }
            : { label: $t('hidden_hide'), run: () => (showHide = true) },
        ]
      : []),
  ]);

  /** What the documents on screen are, if they are all the same. */
  const onlyType = $derived.by(() => {
    const possible = browse.filters.type.length ? browse.filters.type : present;
    return possible.length === 1 ? possible[0] : undefined;
  });

  /** "1 document", "50,000 books". */
  const counted = $derived.by(() => {
    const number = shownQuery ? results.length : (books?.total ?? 0);
    if (shownQuery && number === BEST) {
      return `${new Intl.NumberFormat($locale).format(number)} ${$t('best_results')}`;
    }
    return $countBooks(number, onlyType);
  });
</script>

<svelte:window
  onscroll={onScroll}
  onpagehide={() => {
    keep();
    saveDisplay();
  }}
  ondragover={onDragOver}
  ondragleave={(e) => {
    // Out of the window.
    if (!e.relatedTarget) over = '';
  }}
  ondrop={onDrop}
  onpointermove={onCarry}
  onpointerup={onRelease}
  onpointercancel={letGo}
  onblur={letGo}
  onkeydown={(e) => {
    if (e.key === 'Escape' && carried) letGo();
    else onChosenKey(e);
  }}
/>

<!-- A phone may close a page that is not on screen without telling it. -->
<svelte:document onvisibilitychange={() => document.hidden && keep()} />

<div class={['shell', rail && 'rail', navOpen && 'nav-open', carried && 'carrying']}>
  <!-- Sidebar: the brand and the libraries, fixed to the left. -->
  <aside class="sidebar">
    <div class="sidebar__brand">
      <button class="brand" onclick={() => (q = browse.query = '')} aria-label="Rayonne">
        <span class="brand__mark" aria-hidden="true">R</span>
        <span class="brand__name">Rayonne</span>
      </button>
      <button
        class="rail-btn ghost"
        onclick={() => (rail = !rail)}
        aria-label={$t('libraries')}
        title={$t('libraries')}
      >
        <svg viewBox="0 0 24 24" aria-hidden="true">
          <path d={rail ? 'M9 6l6 6-6 6' : 'M15 6l-6 6 6 6'} />
        </svg>
      </button>
    </div>

    <nav class="nav" aria-label={$t('libraries')}>
      {#if libraries.length > 1 || browse.catalogue === 'all'}
        <button
          class={['nav__item', browse.catalogue === 'all' && 'active', dropClass('all')]}
          data-drop="all"
          onclick={() =>
            pick(
              libraries.map((l) => l.id),
              'all',
            )}
        >
          <svg class="nav__icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M4 19V6a2 2 0 012-2h5v15M13 19V4h5a2 2 0 012 2v13M4 19h16" />
          </svg>
          <span class="txt">{$t('all_libraries')}</span>
        </button>
      {/if}

      {#if catalogues.length}
        <div class="nav__label">{$t('catalogues')}</div>
        {#each catalogues as catalogue (catalogue.id)}
          {const edit = $derived(`${$t('edit_catalogue')}${$t('colon')} ${catalogue.name}`)}
          <div class="nav__row" data-drop={catalogue.id}>
            <button
              class={[
                'nav__item',
                browse.catalogue === catalogue.id && 'active',
                dropClass(catalogue.id),
              ]}
              onclick={() => pick(catalogue.libraries, catalogue.id)}
              title={catalogue.name}
            >
              <svg class="nav__icon" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M4 7h16M4 12h16M4 17h10" />
              </svg>
              <span class="txt">{catalogue.name}</span>
            </button>
            <button
              class="nav__edit"
              aria-label={edit}
              title={edit}
              onclick={() => editCatalogue(catalogue)}
            >
              <span aria-hidden="true">✎</span>
            </button>
          </div>
        {/each}
      {/if}

      <div class="nav__label">{$t('libraries')}</div>
      {#each libraries as lib (lib.id)}
        <button
          class={[
            'nav__item',
            library === lib.id && 'active',
            dropClass(lib.id),
            carried && accepts(lib.id) && 'accepts',
            goal?.id === lib.id && 'drop',
          ]}
          data-drop={lib.id}
          onclick={() => pick([lib.id], '')}
          title={lib.name}
        >
          <span class="lib-dot" style:background-color={dot(lib.id)}></span>
          <span class="txt">{lib.name}</span>
          {#if hidden.libraries.includes(lib.id)}
            <svg class="mark" viewBox="0 0 24 24" role="img" aria-label={$t('hidden_mark')}>
              <title>{$t('hidden_mark')}</title>
              <path
                d="M4 4l16 16M10 6.2A9 9 0 0121 12a13 13 0 01-2.5 3M6.5 7.5A13 13 0 003 12a9.5 9.5 0 0012 5"
              />
            </svg>
          {/if}
        </button>
      {/each}

      <button class="nav__item nav__muted" onclick={() => (showNewLibrary = true)}>
        <svg class="nav__icon" viewBox="0 0 24 24" aria-hidden="true">
          <path d="M12 5v14M5 12h14" />
        </svg>
        <span class="txt">{$t('new_library')}</span>
      </button>
      {#if libraries.length > 1}
        <button class="nav__item nav__muted" onclick={combineLibraries}>
          <svg class="nav__icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M8 6h9a3 3 0 010 6H8m0 0H6m2 0v6M8 12l-3-3m3 3l-3 3" />
          </svg>
          <span class="txt">{$t('combine_libraries')}</span>
        </button>
      {/if}
    </nav>
  </aside>

  <div class={['main-col', dropClass('main')]} data-drop="main">
    <!-- Top bar. BookList measures .appbar to place its own header below. -->
    <header class="appbar">
      <button
        class="nav-toggle ghost"
        onclick={() => (navOpen = !navOpen)}
        aria-label={$t('libraries')}
        aria-expanded={navOpen}
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16" /></svg>
      </button>

      <div class="search">
        <svg class="search__icon" viewBox="0 0 24 24" aria-hidden="true">
          <circle cx="11" cy="11" r="7" /><path d="M21 21l-4-4" />
        </svg>
        <input
          class="search__input"
          type="search"
          placeholder={$t('search')}
          bind:value={q}
          oninput={onSearch}
          aria-label={$t('search')}
        />
      </div>

      <div class="spacer"></div>

      {#if currentRole === 'admin'}
        <button class="pill" onclick={startImport} title={$t('import_calibre')}>
          <svg viewBox="0 0 24 24" aria-hidden="true">
            <path d="M12 3v11M8 10l4 4 4-4M5 16v3a2 2 0 002 2h10a2 2 0 002-2v-3" />
          </svg>
          <span class="txt">{$t('import')}</span>
        </button>
      {/if}
      {#if canWrite}
        <button class="pill primary" onclick={() => (showAddBook = true)} title={$t('add_book')}>
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" /></svg>
          <span class="txt">{$t('add')}</span>
        </button>
      {/if}
      <HideNow />
      <ImportReminder except={currentRole === 'admin' ? library : ''} onShow={showLibrary} />
      <ThemeToggle />
      <AccountMenu {user} {onAdmin} {onLogout} {onPreferences} {onShowHidden} />
    </header>

    <main class="main">
      <div class="page-head">
        <h1>{title}</h1>
        {#if browse.libraries.length && (books || shownQuery)}
          <span class="sub" role="status">{counted}</span>
        {/if}
        <div class="spacer"></div>
        {#if manageItems.length}
          <Menu
            label={toReview ? `${$t('manage')} (${toReview})` : $t('manage')}
            class="chip"
            items={manageItems}
          >
            {#snippet trigger()}
              <svg class="gear" viewBox="0 0 24 24" aria-hidden="true">
                <path d="M4 7h9M19 7h1M4 17h1M11 17h9" />
                <circle cx="16" cy="7" r="2.5" /><circle cx="8" cy="17" r="2.5" />
              </svg>
              {$t('manage')}
              {#if toReview}<span class="badge">{toReview}</span>{/if}
            {/snippet}
          </Menu>
        {/if}
        {#if !q.trim()}
          <div class="modes">
            {#each modes as { mode, icon } (mode)}
              <button
                class={browse.mode === mode ? 'active' : ''}
                aria-pressed={browse.mode === mode}
                aria-label={$t(`view_${mode}`)}
                title={$t(`view_${mode}`)}
                onclick={() => (browse.mode = mode)}
              >
                <svg viewBox="0 0 24 24" aria-hidden="true"><path d={icon} /></svg>
                <span class="txt">{$t(`view_${mode}`)}</span>
              </button>
            {/each}
          </div>
        {/if}
      </div>

      {#if browse.libraries.length}
        <div class="toolrow">
          {#if !q.trim()}
            <span class="sort">
              <ChipSelect>
                <select
                  class="chip on"
                  bind:value={() => browse.sort, sortBy}
                  aria-label={$t('sort')}
                >
                  {#each sorts as sort (sort)}<option value={sort}>
                      {$t(`sort_${sort}`)}
                    </option>{/each}
                </select>
              </ChipSelect>
              <button
                class="chip"
                onclick={() => (browse.descending = !browse.descending)}
                title={$t(browse.descending ? 'descending' : 'ascending')}
                aria-label={$t(browse.descending ? 'descending' : 'ascending')}
              >
                {browse.descending ? '↓' : '↑'}
              </button>
            </span>
          {/if}
          <BookFilters
            bind:this={bookFilters}
            bind:present
            libraries={browse.libraries}
            toCheck={checking ? (books?.toCheck ?? 0) : null}
          />
          <div class="display">
            <ViewPicker onShow={() => (q = browse.query = '')} />
            {#if !q.trim()}<DisplayOptions />{/if}
          </div>
        </div>
      {/if}

      {#if browse.filters.publication.length === 1 && !q.trim()}
        <Periods bind:this={periods} libraries={browse.libraries} />
      {/if}

      {#if currentRole === 'admin'}
        <ImportStatus
          bind:this={importStatus}
          libraryId={library}
          onBooks={() => void refresh()}
          onAccess={(view) => {
            resuming = view;
            showImport = true;
          }}
        />
      {/if}

      {#if error}<p class="error" role="alert">{error}</p>{/if}

      {#if !q.trim() && !filterCount && books?.total && !choosing}
        <Recommendations
          bind:this={recommendations}
          libraries={libraries.length > 1 ? names : null}
          {onOpen}
        />
      {/if}

      <!-- Books stay on screen while others are being looked for. -->
      <!-- With the keyboard, a book moves from its own page. -->
      <div
        class={loading ? 'outdated' : ''}
        aria-busy={loading}
        role="presentation"
        onpointerdown={onGrab}
        ondragstart={(e) => e.preventDefault()}
      >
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
            <CoverFlow {books} {origins} {checking} {onOpen} />
          {:else}
            <BookList
              bind:this={bookList}
              {books}
              {origins}
              selected={isChoosing ? selected : null}
              {choosing}
              onChoose={canSelect ? choose : undefined}
              {checking}
              {onOpen}
            />
          {/if}
        {:else if books}
          <p class="muted">{$t(filterCount ? 'no_match' : 'no_books')}</p>
        {:else if loading}
          <p class="muted">{$t('loading')}</p>
        {/if}
      </div>

      <!-- Below the books: they do not move when it comes, and it stays on screen. -->
      <div class={['choice', isChoosing && 'shown']} bind:this={choiceBar}>
        <span role="status">
          {#if isChoosing}{$t('selected')} {$countBooks(selected.size)}{/if}
        </span>
        {#if isChoosing}
          <button class="wide-only" disabled={!selected.size} onclick={() => moves.choose(many())}>
            {$t('move_to')}
          </button>
          <button
            class="wide-only"
            disabled={!selected.size}
            onclick={() => void moves.trash(many())}
          >
            {$t('move_to_trash')}
          </button>
          {#if selected.size}
            <Menu bind:this={chosenMenu} label={$t('choose_actions')} items={chosenItems} start up>
              {#snippet trigger()}{$t('choose_actions')} ▴{/snippet}
            </Menu>
          {/if}
          <button onclick={chooseNothing}>{$t('cancel')}</button>
        {/if}
      </div>
    </main>
  </div>

  <Footer />

  {#if hint}<p class={['drop-hint', !hint.allowed && 'refused']} role="status">{hint.text}</p>{/if}

  {#if carried}
    <p class="carried" style:left="{carried.x}px" style:top="{carried.y}px" role="status">
      {carriedText(carried.what)}
    </p>
  {/if}

  <!-- Closes the sidebar on a small screen. -->
  <button class="nav-scrim" aria-label={$t('cancel')} onclick={() => (navOpen = false)}></button>
</div>

{#if catDialog}
  <CatalogueDialog
    {libraries}
    catalogue={catDialog === 'edit' ? editing : undefined}
    onClose={() => (catDialog = '')}
    onShow={(chosen) => {
      catDialog = '';
      pick(chosen, '');
    }}
    onSaved={(id, isHere) => {
      // Later, only the list changes, and not what is on screen.
      if (!isHere) return void loadLibraries();
      catDialog = '';
      navOpen = false;
      void loadLibraries(id);
    }}
  />
{/if}

{#if showNewLibrary}
  <NewLibraryDialog onClose={() => (showNewLibrary = false)} onCreated={onLibraryCreated} />
{/if}

{#if showImport && library}
  <ImportCalibreDialog
    libraryId={library}
    {serverPaths}
    onClose={() => (showImport = false)}
    resume={resuming}
    onStarted={() => void importStatus?.load()}
    onAccessLeft={() => (accessLeft = true)}
  />
{/if}

{#if accessLeft}
  <Modal title={$t('import_calibre')} onClose={() => (accessLeft = false)}>
    <p>{$t('nextcloud_access_left')}</p>
  </Modal>
{/if}

{#if showExport && library}
  <ExportCalibreDialog libraryId={library} onClose={() => (showExport = false)} />
{/if}

{#if showAddBook && library}
  <AddBookDialog libraryId={library} onClose={() => (showAddBook = false)} onUploaded={refresh} />
{/if}

{#if choice}
  <ChooseLibraryDialog
    libraries={choice.libraries}
    count={choice.files.files.length + choice.files.folders.length}
    onChoose={(to) => choice && void addTo(to, choice.files)}
    onClose={() => (choice = null)}
  />
{/if}

{#if showBatch && library}
  <BatchDialog
    libraryId={library}
    filters={request.filters}
    chosen={about}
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

{#if showEdit && library && about}
  {const chosen = $derived(about)}
  <EditBooksDialog
    libraryId={library}
    {chosen}
    inOrder={async () => {
      // Without the filters, which some of them may no longer match.
      return (await api.keptBooks(library, request.order, chosen)).books;
    }}
    onStarted={() => (showEdit = false)}
    onClose={() => (showEdit = false)}
  />
{/if}

{#if showType && library}
  <TypeDialog
    libraryId={library}
    filters={request.filters}
    chosen={about}
    total={current?.total ?? 0}
    onChanged={(isHere) => {
      if (isHere) {
        showType = false;
        chooseNothing();
      }
      void refresh();
    }}
    onClose={() => (showType = false)}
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
  <NamesDialog libraryId={library} onChanged={loadBooks} onClose={() => (showNames = false)} />
{/if}

{#if showCompletion && library}
  <CompletionDialog
    libraryId={library}
    filters={request.filters}
    chosen={about}
    total={current?.total ?? 0}
    onChanged={() => void refresh()}
    onClose={() => (showCompletion = false)}
  />
{/if}

{#if showScans && library}
  <ScansDialog
    libraryId={library}
    filters={request.filters}
    chosen={about}
    total={current?.total ?? 0}
    onClose={() => (showScans = false)}
  />
{/if}

{#if showConfirm && library}
  <ConfirmDialog
    libraryId={library}
    filters={request.filters}
    chosen={about}
    total={current?.toCheck ?? 0}
    onChanged={(isHere) => {
      if (isHere) {
        showConfirm = false;
        chooseNothing();
      }
      void refresh();
    }}
    onClose={() => (showConfirm = false)}
  />
{/if}

{#if showCleaning && library}
  <CleaningDialog
    libraryId={library}
    books={about ?? undefined}
    onClose={() => (showCleaning = false)}
    onOpen={(id) => {
      showCleaning = false;
      onOpen(id);
    }}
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

{#if showHide && library}
  <HideLibraryDialog
    library={{ id: library, name: names.get(library) ?? '' }}
    onClose={() => (showHide = false)}
  />
{/if}
{#if showMembers && currentRole === 'admin'}
  <Modal title={$t('share_library')} onClose={() => (showMembers = false)} busy={sharing} wide>
    <LibraryMembers
      libraryId={library}
      bind:busy={sharing}
      onChanged={() => {
        void loadLibraries();
        void recommendations?.load();
      }}
    />
  </Modal>
{/if}

{#if showTrash && library}
  <TrashDialog
    libraryId={library}
    canPurge={currentRole === 'admin'}
    onClose={() => (showTrash = false)}
    onRestored={refresh}
  />
{/if}

<style>
  /* ============ The sidebar is fixed, the content scrolls with the window ============ */
  .shell {
    --sidebar-w: 252px;
    --top-h: 3.9rem;
  }
  .shell.rail {
    --sidebar-w: 74px;
  }

  .sidebar {
    position: fixed;
    inset: 0 auto var(--footer-h) 0;
    z-index: 30;
    width: var(--sidebar-w);
    display: flex;
    flex-direction: column;
    background: var(--surface-2);
    border-right: 1px solid var(--line);
    transition:
      width 0.26s var(--ease),
      transform 0.26s var(--ease);
  }
  .sidebar__brand {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    min-height: var(--top-h);
    padding: 0 var(--space-4);
    border-bottom: 1px solid var(--line-soft);
  }
  .rail-btn {
    margin-left: auto;
    width: 2rem;
    height: 2rem;
    padding: 0;
    display: grid;
    place-items: center;
    color: var(--muted);
    border-radius: var(--radius-sm);
  }
  .rail-btn svg {
    width: 1.1rem;
    height: 1.1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .shell.rail .brand__name {
    display: none;
  }
  .shell.rail .rail-btn {
    margin: 0 auto;
  }

  .nav {
    flex: 1;
    overflow-y: auto;
    padding: var(--space-3) var(--space-2);
    display: flex;
    flex-direction: column;
    gap: var(--space-0);
  }
  .nav__label {
    padding: var(--space-3) var(--space-3) var(--space-1);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .shell.rail .nav__label {
    height: 0.6rem;
    padding: var(--space-2) 0;
    overflow: hidden;
    color: transparent;
  }
  .nav__item {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    width: 100%;
    padding: var(--space-2) var(--space-3);
    border: 1px solid transparent;
    border-radius: var(--radius);
    background: transparent;
    color: var(--ink);
    text-align: left;
    position: relative;
  }
  .nav__item:hover:not(:disabled) {
    background: var(--surface-3);
    border-color: transparent;
  }
  .nav__item.active {
    background: var(--surface);
    color: var(--accent);
    box-shadow: var(--shadow-sm);
    font-weight: var(--weight-medium);
  }
  .nav__item.active::before {
    content: '';
    position: absolute;
    left: 0;
    top: 20%;
    bottom: 20%;
    width: 3px;
    border-radius: 0 var(--radius-xs) var(--radius-xs) 0;
    background: var(--accent);
  }
  .nav__muted {
    color: var(--muted);
  }
  .nav__icon {
    flex: 0 0 auto;
    width: 1.15rem;
    height: 1.15rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.9;
    stroke-linecap: round;
    stroke-linejoin: round;
    color: var(--muted);
  }
  .nav__item.active .nav__icon {
    color: var(--accent);
  }
  .mark {
    flex: 0 0 auto;
    width: 1rem;
    height: 1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.9;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .lib-dot {
    flex: 0 0 auto;
    width: 0.6rem;
    height: 0.6rem;
    margin: 0 var(--space-1);
    border-radius: var(--radius-pill);
  }
  .nav__item .txt {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nav__row {
    position: relative;
    display: flex;
  }
  .nav__row .nav__item {
    padding-right: var(--space-7);
  }
  /* Beside the button of the catalogue, not in it: large enough for a finger. */
  .nav__edit {
    position: absolute;
    inset: 0 0 0 auto;
    display: grid;
    place-items: center;
    width: 2.75rem;
    min-height: 2.25rem;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: none;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  /* Where the pointer can hover, it only shows when it is of use. */
  @media (hover: hover) {
    .nav__row:not(:hover, :focus-within) .nav__edit {
      opacity: 0;
    }
  }
  @media (hover: none) {
    .nav__item {
      min-height: 2.75rem;
    }
  }
  .nav__edit:hover {
    color: var(--accent);
  }
  .shell.rail .nav__item {
    justify-content: center;
    padding: var(--space-2);
  }
  .shell.rail .nav__item .txt,
  .shell.rail .nav__edit {
    display: none;
  }

  /* ============ Files dragged over the page ============ */
  .nav__item.drop,
  .nav__item.no-drop {
    outline: 2px dashed var(--accent);
    outline-offset: -2px;
    background: color-mix(in srgb, var(--accent) 12%, var(--surface-2));
  }
  .main-col.drop::after,
  .main-col.no-drop::after {
    content: '';
    position: fixed;
    inset: 0 0 var(--footer-h) var(--sidebar-w);
    z-index: 25;
    border: 3px dashed var(--accent);
    background: color-mix(in srgb, var(--accent) 8%, transparent);
    pointer-events: none;
  }
  .nav__item.no-drop {
    outline-color: var(--danger);
    background: color-mix(in srgb, var(--danger) 12%, var(--surface-2));
  }
  .main-col.no-drop::after {
    border-color: var(--danger);
    background: color-mix(in srgb, var(--danger) 8%, transparent);
  }
  .drop-hint {
    position: fixed;
    bottom: calc(var(--footer-h) + var(--space-5));
    left: 50%;
    z-index: 35;
    max-width: calc(100vw - 2 * var(--space-4));
    margin: 0;
    padding: var(--space-3) var(--space-4);
    border: 2px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow-lg);
    font-weight: var(--weight-bold);
    overflow-wrap: anywhere;
    transform: translateX(-50%);
    pointer-events: none;
  }
  .carrying {
    cursor: grabbing;
    user-select: none;
  }
  .carrying .nav > :global(*):not(.accepts) {
    opacity: 0.45;
  }
  .accepts {
    outline: 2px dashed var(--accent);
    outline-offset: -2px;
  }
  .carried {
    position: fixed;
    z-index: 35;
    max-width: 20rem;
    margin: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow-lg);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
    pointer-events: none;
  }
  .drop-hint.refused {
    border-color: var(--danger);
    color: var(--danger);
  }

  /* ============ Main column ============ */
  .main-col {
    margin-left: var(--sidebar-w);
    min-height: 100vh;
    padding-bottom: var(--footer-h);
    display: flex;
    flex-direction: column;
    transition: margin-left 0.26s var(--ease);
  }
  .main {
    flex: 1;
    padding: var(--space-5) var(--space-6) var(--space-8);
  }

  /* The rest of .appbar is in app.css. */
  .appbar :global(.theme-toggle) {
    color: var(--muted);
  }
  .nav-toggle {
    display: none;
    width: 2.4rem;
    height: 2.4rem;
    padding: 0;
    place-items: center;
    color: var(--muted);
    border-radius: var(--radius-sm);
  }
  .nav-toggle svg {
    width: 1.3rem;
    height: 1.3rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }

  /* Search field with its icon. */
  .search {
    position: relative;
    flex: 1;
    max-width: 560px;
  }
  .search__icon {
    position: absolute;
    left: var(--space-3);
    top: 50%;
    transform: translateY(-50%);
    width: 1.1rem;
    height: 1.1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
    color: var(--faint);
    pointer-events: none;
  }
  .search__input {
    width: 100%;
    border-radius: var(--radius-pill);
    padding-left: var(--space-7);
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: var(--space-2);
    border-radius: var(--radius-pill);
    padding-inline: var(--space-4);
    white-space: nowrap;
  }
  .pill svg,
  .gear {
    flex: none;
    width: 1rem;
    height: 1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .gear {
    margin-right: var(--space-2);
  }
  .badge {
    margin-left: var(--space-2);
    padding: 0 var(--space-2);
    border-radius: var(--radius-pill);
    background: var(--accent);
    color: var(--accent-ink);
    font-size: var(--text-xs);
    line-height: var(--leading-normal);
  }

  /* ============ Header of the page ============ */
  .page-head {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    flex-wrap: wrap;
    margin-bottom: var(--space-4);
  }
  .page-head h1 {
    margin: 0;
    font-family: var(--font-serif);
    font-weight: var(--weight-medium);
    font-size: var(--text-2xl);
    letter-spacing: 0.2px;
  }
  .page-head .sub {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .page-head .spacer {
    flex: 1;
  }

  .toolrow {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-bottom: var(--space-5);
  }
  .display {
    display: flex;
    gap: var(--space-2);
    margin-left: auto;
  }

  .outdated {
    opacity: 0.6;
  }
  .sort {
    display: inline-flex;
    gap: var(--space-1);
  }
  .choice.shown {
    display: flex;
    position: sticky;
    z-index: 4;
    bottom: calc(var(--footer-h) + var(--space-2));
    align-items: center;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-3);
    width: fit-content;
    max-width: 100%;
    margin-top: var(--space-3);
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow-lg);
  }

  /* Behind the sidebar, on a small screen only. */
  .nav-scrim {
    display: none;
    position: fixed;
    inset: 0;
    z-index: 20;
    border: none;
    border-radius: 0;
  }
  /* It is a button, but does not look like one, even when hovered. */
  .nav-scrim,
  .nav-scrim:is(:hover, :active):not(:disabled) {
    background: var(--scrim);
    transform: none;
  }

  /* ============ Small screen: the sidebar slides ============ */
  @media (max-width: 820px) {
    /* The menu has them too. */
    .wide-only {
      display: none;
    }
    .main {
      padding-inline: var(--space-4);
    }
    /* Icons are enough: the names are still there for screen readers. */
    .pill .txt,
    .modes .txt {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
    .pill {
      padding-inline: var(--space-3);
    }
    .display {
      margin-left: 0;
    }
    .appbar {
      gap: var(--space-2);
      padding-inline: var(--space-3);
    }
    .appbar .spacer {
      display: none;
    }
    .main-col {
      margin-left: 0;
    }
    .sidebar {
      transform: translateX(-100%);
      /* Out of reach of the keyboard, once it has slid away. */
      visibility: hidden;
      transition:
        transform 0.26s var(--ease),
        visibility 0s 0.26s;
    }
    .shell.nav-open .sidebar {
      transform: none;
      visibility: visible;
      transition: transform 0.26s var(--ease);
      /* Not when it is hidden: the shadow would show at the edge. */
      box-shadow: var(--shadow-lg);
    }
    .shell.nav-open .nav-scrim {
      display: block;
    }
    .nav-toggle {
      display: grid;
    }
    /* A sidebar that slides is never narrow. */
    .shell.rail {
      --sidebar-w: 252px;
    }
    .shell.rail .brand__name {
      display: inline;
    }
    .shell.rail .nav__item .txt,
    .shell.rail .nav__label {
      display: revert;
      height: auto;
    }
    .shell.rail .nav__edit {
      display: grid;
    }
  }
</style>
