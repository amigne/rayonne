<script lang="ts">
  import { untrack } from 'svelte';
  import {
    browse,
    columns,
    place,
    sortBy,
    sorts,
    type Column,
    type Sort,
    type ViewMode,
  } from '../lib/browse.svelte';
  import type { Book, BookPages } from '../lib/books.svelte';
  import { adds, held, isIn, swallowClick, touched, type Area } from '../lib/choosing';
  import { covers } from '../lib/covers';
  import { byline, cardTitle, inSeries, issueDate, locale, shownTitle, t } from '../lib/i18n';
  import { languageName } from '../lib/languages';
  import { spine, SPINE, THINNEST } from '../lib/looks';
  import { onResize } from '../lib/steady';
  import type { Box } from '../lib/taken';
  import CheckBadge from './CheckBadge.svelte';
  import Cover from './Cover.svelte';
  import TakenBook from './TakenBook.svelte';
  import TypeBadge from './TypeBadge.svelte';

  // Shows a list of any length. Only the books on screen, and a few around, are in
  // the page: their sizes are known, so that the others only take up space.
  let {
    books,
    origins,
    selected = null,
    choosing = false,
    onChoose,
    checking,
    onOpen,
  }: {
    books: BookPages;
    /** Names of the libraries, if they matter. */
    origins: Map<string, string> | null;
    /** The books chosen so far, if there are some or if the user chooses some. */
    selected?: ReadonlySet<string> | null;
    /** Clicks choose books instead of opening them. */
    choosing?: boolean;
    /** Chooses these books instead of the others, with them, or the contrary of now. Without
     * it, the user cannot choose books. `cut` tells that there were too many of them. */
    onChoose?: (ids: string[], how: 'only' | 'add' | 'toggle', cut?: boolean) => void;
    /** Shows which books are to check. */
    checking: boolean;
    onOpen: (bookId: string) => void;
  } = $props();

  interface Layout {
    /** Books side by side in a line. */
    perLine: number;
    /** Height of a line, and the space between two. */
    line: number;
    gap: number;
  }

  const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);

  let list = $state<HTMLElement | null>(null);
  let head = $state<HTMLElement | null>(null);
  let width = $state(0);
  /** What is on screen, from the start of the list. */
  let position = $state(0);
  let viewport = $state(0);

  /** Height of a card: its cover, two lines of title, the authors and the library. */
  const cardHeight = (cardWidth: number) =>
    (cardWidth - rem - 2) * 1.5 + (origins ? 7.1 : 5.6) * rem;

  const layout = $derived.by((): Layout => {
    if (browse.mode === 'list') return { perLine: 1, line: 3.25 * rem, gap: 0 };
    if (browse.mode === 'shelves') {
      const room = width - 2 * rem;
      return { perLine: Math.max(1, Math.floor((room + 2) / (SPINE + 2))), line: 260, gap: rem };
    }
    const perLine = Math.max(1, Math.floor((width + rem) / (browse.coverSize + rem)));
    return { perLine, line: cardHeight((width - rem * (perLine - 1)) / perLine), gap: rem };
  });
  const step = $derived(layout.line + layout.gap);

  // The table of the list.
  const shownColumns = $derived(
    columns.filter((c) => browse.columns.includes(c) && (c !== 'library' || origins)),
  );
  const TITLE = 11;
  /** Least width of each column, in rem, and its share of what is left. */
  const widths: Record<Column, [number, number]> = {
    type: [8, 0.6],
    author: [9, 2],
    series: [8, 1.5],
    tags: [8, 1.5],
    publisher: [8, 1.2],
    published: [7, 0.6],
    language: [6, 0.6],
    format: [5.5, 0.6],
    pages: [5, 0.4],
    rating: [5, 0.4],
    status: [6, 0.5],
    added: [7, 0.6],
    library: [8, 1],
  };
  const template = $derived(
    [
      `minmax(${TITLE}rem, 3fr)`,
      ...shownColumns.map((c) => `minmax(${widths[c][0]}rem, ${widths[c][1]}fr)`),
    ].join(' '),
  );
  /** A table that is too wide scrolls sideways; its head cannot follow the page then. */
  const least = $derived(shownColumns.reduce((sum, c) => sum + widths[c][0], TITLE) * rem);
  const tooWide = $derived(browse.mode === 'list' && least > width);

  function clickHead(sort: Sort): void {
    if (browse.sort === sort) browse.descending = !browse.descending;
    else sortBy(sort);
  }
  const isSort = (column: Column | 'title'): column is Column & Sort =>
    (sorts as readonly string[]).includes(column);

  const lines = $derived(Math.ceil(books.total / layout.perLine));
  const height = $derived(lines * step - layout.gap);
  const firstLine = $derived(Math.max(0, Math.floor(position / step) - 2));
  const lastLine = $derived(Math.ceil((position + viewport) / step) + 2);
  const first = $derived(Math.min(firstLine * layout.perLine, Math.max(0, books.total - 1)));
  const last = $derived(Math.min(books.total, lastLine * layout.perLine) - 1);
  const places = $derived(
    Array.from({ length: Math.max(0, last - first + 1) }, (_, i) => first + i),
  );

  /** The lines that are in the page. */
  const shelves = $derived([...new Set(places.map((i) => Math.floor(i / layout.perLine)))]);

  /** Where the head of the table stays. */
  // eslint-disable-next-line svelte/prefer-writable-derived -- measured once the page is there
  let headTop = $state(0);
  $effect(() => {
    headTop = document.querySelector<HTMLElement>('.appbar')?.offsetHeight ?? 0;
  });

  /** Another component shows this mode, and is about to replace this one. */
  const leaving = $derived(browse.mode === 'carousel');

  /** Height of what stays above the list. */
  const barHeight = () =>
    (document.querySelector<HTMLElement>('.appbar')?.offsetHeight ?? 0) +
    (tooWide ? 0 : (head?.offsetHeight ?? 0));

  /** The layout to have, and the one in which the place was last restored. */
  const wanted = $derived(`${browse.mode} ${layout.perLine} ${step}`);
  let shown = '';

  /** Where the list was in the window. */
  let top = 0;
  /** Keeps the same books on screen when what is above them has another height, such as
   * suggestions that arrive later, unless the start of the list is there too. */
  function hold(): void {
    if (!list) return;
    const by = list.getBoundingClientRect().top - top;
    if (shown === wanted && !leaving && position > 0) {
      window.scrollBy({ top: by, behavior: 'instant' });
    }
    look();
  }
  $effect(() => (list ? onResize(list, hold) : undefined));

  /** Looks at what is on screen, and remembers it. */
  function look(): void {
    // Not laid out yet, or no longer the same way: the scrolling is not the user's.
    if (!list || shown !== wanted || leaving) return;
    top = list.getBoundingClientRect().top;
    position = barHeight() - top;
    viewport = window.innerHeight - barHeight();
    const line = Math.min(Math.max(0, Math.floor(position / step)), Math.max(0, lines - 1));
    const start = line * layout.perLine;
    // The same book as before, as long as it is in this line: taking the first one
    // would go a little further back each time the layout changes.
    const index = place.current?.index ?? 0;
    place.current = {
      index: index >= start && index < start + layout.perLine ? index : start,
      offset: position - line * step,
      page: window.scrollY,
    };
  }

  /** Goes back to the place that was on screen, exactly if the layout is the same. */
  function restore(exactly: boolean): void {
    const at = place.current;
    if (!list) return;
    const line = Math.floor((at?.index ?? 0) / layout.perLine);
    // The lines may have had another height when it was remembered.
    const offset = exactly ? Math.min(at?.offset ?? 0, layout.line) : 0;
    if (at && (exactly || at.index > 0)) {
      // It may still have the height of the former layout, too low to scroll that far.
      list.style.height = `${height}px`;
      const top = list.getBoundingClientRect().top + window.scrollY - barHeight();
      window.scrollTo(0, top + line * step + offset);
    }
  }

  // Layout and books on screen.
  let shownMode: ViewMode | undefined;
  let shownBooks: BookPages | undefined;
  $effect(() => {
    const now = wanted;
    if (!width || leaving || (now === shown && books === shownBooks)) return;
    const exactly = !shown || (books !== shownBooks && browse.mode === shownMode);
    shown = now;
    shownMode = browse.mode;
    shownBooks = books;
    untrack(() => {
      restore(exactly);
      look();
    });
  });

  $effect(() => books.show(first, last));

  // Choosing books with the mouse and the keyboard, as in a file manager.
  let root = $state<HTMLElement | null>(null);
  /** The shelves have their own gestures. */
  const gestures = $derived(!!onChoose && (browse.mode === 'grid' || browse.mode === 'list'));
  /** Where a range starts: the last book that was clicked. */
  let anchor: { id: string; index: number } | null = null;
  /** The book that has the focus, or had it last. */
  let cursor = 0;
  /** Only the last range counts: some have to be asked to the server. */
  let turn = 0;

  async function choosePlaces(
    [from, to]: [number, number],
    how: 'only' | 'add',
    keep: (index: number) => boolean = () => true,
  ): Promise<void> {
    const now = ++turn;
    const asked = books;
    let ids: string[];
    try {
      ids = await asked.ids(from, to);
    } catch (e) {
      asked.error = e;
      return;
    }
    if (now !== turn || asked !== books) return;
    onChoose?.(
      ids.filter((_, i) => keep(from + i)),
      how,
      to - from >= ids.length && ids.length > 0,
    );
  }

  async function chooseRange(index: number, add: boolean): Promise<void> {
    const start = anchor;
    let from = index;
    if (start) {
      // Another order or other filters may have put it elsewhere.
      const at = await books.locate(start.id, start.index);
      if (books.get(at)?.id === start.id) from = at;
    }
    if (from === index) setAnchor(index);
    await choosePlaces([Math.min(from, index), Math.max(from, index)], add ? 'add' : 'only');
  }
  function setAnchor(index: number): void {
    const id = books.get(index)?.id;
    anchor = id ? { id, index } : null;
  }

  function toggle(index: number): void {
    const book = books.get(index);
    if (!book) return;
    turn += 1;
    setAnchor(index);
    onChoose?.([book.id], 'toggle');
  }

  function click(book: Book, index: number, e: MouseEvent): void {
    cursor = index;
    if (gestures && e.shiftKey) void chooseRange(index, adds(e));
    else if (choosing || (gestures && adds(e))) toggle(index);
    else {
      setAnchor(index);
      onOpen(book.id);
    }
  }

  /** A rectangle that the mouse draws: where it started in the list, and where it is in
   * the window. */
  let drawn = $state.raw<{ x: number; y: number; to: [number, number]; add: boolean } | null>(null);
  let isDrawn = $state(false);
  /** Goes up when the page scrolls under the pointer. */
  let scrolled = $state(0);
  const inList = (x: number, y: number) => {
    const { left, top } = list!.getBoundingClientRect();
    return { x: x - left, y: y - top };
  };
  const rectangle = $derived.by((): { area: Area | null; style: string } | null => {
    void scrolled;
    if (!drawn || !isDrawn || !list) return null;
    const to = inList(...drawn.to);
    const { perLine, line, gap } = layout;
    const tiles = { perLine, width, line, gap, total: books.total };
    const origin = list.getBoundingClientRect();
    const [left, right] = [drawn.x, to.x].sort((a, b) => a - b).map((x) => x + origin.left);
    const [top, bottom] = [drawn.y, to.y]
      .sort((a, b) => a - b)
      .map((y) => Math.max(barHeight(), Math.min(window.innerHeight, y + origin.top)));
    return {
      area: touched(drawn, to, tiles),
      style: `left: ${left}px; top: ${top}px; width: ${right - left}px; height: ${bottom - top}px`,
    };
  });

  function startDrawing(e: PointerEvent): void {
    if (!gestures || !root || !list || e.pointerType !== 'mouse' || e.button !== 0) return;
    const at = e.target;
    if (!(at instanceof Element) || !(root.contains(at) || at.contains(root))) return;
    // The head sorts, a book is carried, and the scroll bar of a wide table scrolls it.
    if (at.closest('.head') || held(e)) return;
    if (at === root && e.offsetY > root.clientHeight) return;
    drawn = { ...inList(e.clientX, e.clientY), to: [e.clientX, e.clientY], add: adds(e) };
  }
  function onMousedown(e: MouseEvent): void {
    if (!drawn || (e.target instanceof Element && e.target.closest('[data-book]'))) return;
    // No text is selected, and the keys are for the list.
    e.preventDefault();
    root?.focus({ preventScroll: true });
  }
  function draw(e: PointerEvent): void {
    if (!drawn || !list) return;
    const now = inList(e.clientX, e.clientY);
    if (!isDrawn && Math.hypot(now.x - drawn.x, now.y - drawn.y) < 6) return;
    drawn = { ...drawn, to: [e.clientX, e.clientY] };
    if (isDrawn) return;
    isDrawn = true;
    requestAnimationFrame(scrollAtEdge);
  }
  /** Room at the bottom for what is fixed there. */
  const bottomRoom = () =>
    (document.querySelector<HTMLElement>('.footer')?.offsetHeight ?? 0) +
    (document.querySelector<HTMLElement>('.choice')?.offsetHeight ?? 0);
  function scrollAtEdge(): void {
    if (!drawn || !isDrawn) return;
    const EDGE = 48;
    const y = drawn.to[1];
    const above = y - (barHeight() + EDGE);
    const below = y - (window.innerHeight - bottomRoom() - EDGE);
    const by = above < 0 ? above : below > 0 ? below : 0;
    if (by) window.scrollBy({ top: Math.max(-40, Math.min(40, by / 2)), behavior: 'instant' });
    requestAnimationFrame(scrollAtEdge);
  }
  function stopDrawing(): void {
    drawn = null;
    isDrawn = false;
  }
  function endDrawing(e: PointerEvent): void {
    if (!drawn) return;
    const { add } = drawn;
    const area = rectangle?.area;
    const moved = isDrawn;
    stopDrawing();
    if (moved) {
      swallowClick();
      if (!area) {
        if (!add) onChoose?.([], 'only');
        return;
      }
      const { perLine } = layout;
      const from = area.lines[0] * perLine + area.columns[0];
      const to = Math.min(area.lines[1] * perLine + area.columns[1], books.total - 1);
      setAnchor(from);
      cursor = from;
      void choosePlaces([from, to], add ? 'add' : 'only', (index) => isIn(area, index, perLine));
      return;
    }
    // A line opens its book, as a click on it tells.
    if (e.target instanceof Element && e.target.closest('[data-book]')) return;
    if (!add && !e.shiftKey) onChoose?.([], 'only');
  }
  $effect(() => {
    if (!gestures || !root) return;
    // The margins around the books are an empty place too.
    const around = root.closest<HTMLElement>('main') ?? root;
    around.addEventListener('pointerdown', startDrawing);
    around.addEventListener('mousedown', onMousedown);
    return () => {
      around.removeEventListener('pointerdown', startDrawing);
      around.removeEventListener('mousedown', onMousedown);
      stopDrawing();
    };
  });
  const isChosen = (book: Book, index: number): boolean => {
    if (!rectangle) return selected?.has(book.id) ?? false;
    const { area } = rectangle;
    if (area && isIn(area, index, layout.perLine)) return true;
    return !!drawn?.add && (selected?.has(book.id) ?? false);
  };

  /** The book to give the focus to, once it is in the page. */
  let focusing = $state<number | null>(null);
  function focusAt(index: number): void {
    if (!list || !books.total) return;
    cursor = Math.max(0, Math.min(index, books.total - 1));
    const top = list.getBoundingClientRect().top + Math.floor(cursor / layout.perLine) * step;
    const above = top - barHeight();
    const below = top + layout.line - (window.innerHeight - bottomRoom());
    if (above < 0 || below > 0) {
      window.scrollBy({ top: above < 0 ? above : below, behavior: 'instant' });
    }
    focusing = cursor;
  }
  $effect(() => {
    if (focusing === null || !root) return;
    const book = places.includes(focusing) ? books.get(focusing) : undefined;
    const button = book && root.querySelector<HTMLElement>(`[data-book="${book.id}"]`);
    // The keys still have to come here meanwhile.
    (button ?? root).focus({ preventScroll: true });
    if (button) focusing = null;
  });
  /** Gives the focus to the list, where it was. */
  export function focus(): void {
    focusAt(cursor);
  }
  // The book that had the focus may be gone.
  let hadFocus = false;
  $effect.pre(() => {
    void books;
    hadFocus = !!root?.contains(document.activeElement);
  });
  $effect(() => {
    void books;
    if (gestures && hadFocus && document.activeElement === document.body) untrack(focus);
  });

  function onFocusin(e: FocusEvent): void {
    const id = e.target instanceof HTMLElement ? e.target.dataset.book : undefined;
    if (id) cursor = places.find((index) => books.get(index)?.id === id) ?? cursor;
  }

  const onBook = (e: KeyboardEvent): boolean =>
    e.target === root || (e.target instanceof HTMLElement && !!e.target.dataset.book);

  function onKeydown(e: KeyboardEvent): void {
    if (!gestures || e.altKey || !onBook(e)) return;
    const inGrid = browse.mode === 'grid';
    const to: Record<string, number> = {
      ArrowUp: cursor - layout.perLine,
      ArrowDown: cursor + layout.perLine,
      ...(inGrid && { ArrowLeft: cursor - 1, ArrowRight: cursor + 1 }),
      Home: 0,
      End: books.total - 1,
    };
    if (e.key === ' ') {
      if (!e.repeat) toggle(cursor);
    } else if (e.key.toLowerCase() === 'a' && adds(e) && !e.shiftKey) {
      void choosePlaces([0, books.total - 1], 'only');
    } else if (e.key in to) {
      const index = to[e.key];
      const isThere = index >= 0 && index < books.total;
      if (e.shiftKey && !anchor) setAnchor(cursor);
      if (isThere) focusAt(index);
      if (e.shiftKey && isThere) void chooseRange(index, adds(e));
    } else return;
    e.preventDefault();
  }
  /** The space bar would click when it goes up. */
  function onKeyup(e: KeyboardEvent): void {
    if (gestures && e.key === ' ' && onBook(e)) e.preventDefault();
  }

  // The book that is taken off its shelf to show its cover, one at a time.
  interface Taken {
    book: Book;
    button: HTMLElement;
    spine: Box;
    room: Box;
  }
  let taken = $state.raw<Taken | null>(null);
  /** It has left its place, which looks empty. */
  let out = $state(false);
  let back = $state(false);
  /** What to take once the pointer stays, its cover is there, and the other book is back. */
  interface Next {
    book: Book;
    button: HTMLElement;
    ready: boolean;
  }
  let next: Next | null = null;
  let waiting: ReturnType<typeof setTimeout> | undefined;

  /** So that a pointer that only crosses the shelf does not take every book. */
  const DELAY = 120;
  /** After this time, a book comes without its cover. */
  const PATIENCE = 1000;

  function take(book: Book, button: HTMLElement): void {
    if (taken?.button === button && !back) return;
    forgetNext();
    const wanted: Next = { book, button, ready: !book.has_cover };
    next = wanted;
    waiting = setTimeout(() => {
      waiting = undefined;
      takeNext();
    }, DELAY);
    if (book.has_cover) {
      const enough = new Promise((resolve) => setTimeout(resolve, PATIENCE));
      void Promise.race([covers.first(book.id), enough]).then(() => {
        wanted.ready = true;
        takeNext();
      });
    }
    if (taken) back = true;
  }

  function forgetNext(): void {
    clearTimeout(waiting);
    waiting = undefined;
    if (next && next.book !== taken?.book) covers.release(next.book.id);
    next = null;
  }

  function takeNext(): void {
    if (waiting || taken || !next?.ready || !next.button.isConnected) return;
    const { book, button } = next;
    next = null;
    const { left, top, width, height } = button.getBoundingClientRect();
    const around = button.closest('.booklist')!.getBoundingClientRect();
    const foot = document.querySelector<HTMLElement>('.footer')?.offsetHeight ?? 0;
    const above = barHeight();
    out = back = false;
    taken = {
      book,
      button,
      spine: { left, top, width, height },
      room: {
        left: around.left,
        top: above,
        width: around.width,
        height: window.innerHeight - foot - above,
      },
    };
  }

  /** The pointer or the focus goes elsewhere, for instance to the cover itself. */
  function putBack(to: EventTarget | null = null): void {
    if (to instanceof Element && (to === taken?.button || to.closest('.taken'))) return;
    forgetNext();
    if (taken) back = true;
  }

  function isBack(): void {
    taken = null;
    out = back = false;
    // It waited for this one.
    takeNext();
  }

  /** The shelf moves under the book, which would no longer be in front of its place. */
  function drop(): void {
    const focused = document.activeElement;
    // One book may be on its way back while another one waits.
    const book = [next, taken].find((one) => one?.button === focused)?.book;
    forgetNext();
    taken = null;
    out = back = false;
    // The focus may have moved the page: the book comes once this is over.
    if (book && focused instanceof HTMLElement && focused.matches(':focus-visible')) {
      take(book, focused);
    }
  }
  $effect(() => forgetNext);
  // The books or the mode are no longer the same.
  $effect(() => {
    void books;
    if (browse.mode !== 'shelves') untrack(drop);
    return () => untrack(drop);
  });

  // Covers of the shelves on screen, then of those around, for the books to come off with
  // them. Nothing is loaded for shelves that go past, nor where there is only a finger.
  const hovers = matchMedia('(any-hover: hover)').matches;
  const QUIET = 250;
  const ahead = $derived.by((): Book[] => {
    if (!hovers || browse.mode !== 'shelves' || leaving) return [];
    const seen = (index: number) => {
      const line = Math.floor(index / layout.perLine);
      return (line + 1) * step > position && line * step < position + viewport;
    };
    return [...places.filter(seen), ...places.filter((index) => !seen(index))]
      .map((index) => books.get(index))
      .filter((book) => book !== undefined);
  });
  $effect(() => {
    const now = ahead;
    covers.keep(new Set(now.map((book) => book.id)));
    const timer = setTimeout(() => covers.want(now), QUIET);
    return () => clearTimeout(timer);
  });
  $effect(() => () => covers.want([]));

  const number = $derived(new Intl.NumberFormat($locale, { maximumFractionDigits: 1 }));
  const day = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium' }));
  // Publication days are the same everywhere.
  const utcDay = $derived(
    new Intl.DateTimeFormat($locale, { dateStyle: 'medium', timeZone: 'UTC' }),
  );

  function cell(book: Book, column: Exclude<Column, 'status'>): string {
    switch (column) {
      case 'type':
        return $t(`type_${book.type}`);
      case 'author':
        return book.authors.join(', ');
      case 'series':
        return $inSeries(book);
      case 'tags':
        return book.tags.join(', ');
      case 'publisher':
        return book.publisher ?? '';
      case 'published':
        if (book.issue) return book.issue.date ? $issueDate(book.issue.date, true) : '';
        return book.published ? utcDay.format(new Date(book.published)) : '';
      case 'language':
        return book.languages.map($languageName).join(', ');
      case 'format':
        return book.formats.join(', ');
      case 'pages':
        return book.pages === null ? '' : number.format(book.pages);
      case 'rating':
        return book.rating === null ? '' : `★ ${number.format(book.rating)}`;
      case 'added':
        return day.format(new Date(book.added));
      case 'library':
        return origins?.get(book.library_id) ?? '';
    }
  }
</script>

<svelte:window
  onscroll={() => {
    drop();
    look();
    if (drawn) scrolled += 1;
  }}
  onresize={() => {
    drop();
    hold();
  }}
  onpointermove={draw}
  onpointerup={endDrawing}
  onpointercancel={stopDrawing}
  onblur={stopDrawing}
/>

{#snippet status(book: Book)}
  {#if book.status !== 'unread'}
    <span class="status">{$t(`status_${book.status}`)}</span>
  {/if}
{/snippet}

{#snippet header(column: Column | 'title')}
  {#if isSort(column) || column === 'title'}
    {const sorted = $derived(browse.sort === column)}
    <div
      role="columnheader"
      aria-sort={sorted ? (browse.descending ? 'descending' : 'ascending') : undefined}
    >
      <button onclick={() => clickHead(column)}>
        {$t(`column_${column}`)}<span aria-hidden="true">
          {sorted ? (browse.descending ? ' ↓' : ' ↑') : ''}
        </span>
      </button>
    </div>
  {:else}
    <div role="columnheader">{$t(`column_${column}`)}</div>
  {/if}
{/snippet}

<!-- Lines from `firstLine`, with the books that are in the page. -->
{#snippet table()}
  {#each places as index (index)}
    {const book = $derived(books.get(index))}
    <div
      class={['row', book && isChosen(book, index) && 'selected']}
      role="row"
      aria-rowindex={index + 2}
      style:grid-template-columns={template}
    >
      {#if book}
        <div class="name" role="cell" data-carry={book.id}>
          <Cover bookId={book.id} hasCover={book.has_cover} alt="" title={$cardTitle(book)} />
          <button
            class="card__title"
            data-book={book.id}
            aria-pressed={selected?.has(book.id)}
            onclick={(e) => click(book, index, e)}
          >
            {$shownTitle(book)}
          </button>
          {#if checking && book.to_check}<CheckBadge />{/if}
        </div>
        {#each shownColumns as column (column)}
          <div role="cell" class="cell-{column}">
            {#if column === 'status'}{@render status(book)}{:else}{cell(book, column)}{/if}
          </div>
        {/each}
      {/if}
    </div>
  {/each}
{/snippet}

{#snippet shelf(line: number)}
  {const start = $derived(line * layout.perLine)}
  {const full = $derived(start + layout.perLine <= books.total)}
  <div class="shelf">
    {#each places.filter((i) => i >= start && i < start + layout.perLine) as index (index)}
      {const book = $derived(books.get(index))}
      {#if book}
        {const look = $derived(spine(book))}
        {const by = $derived($byline(book))}
        <button
          data-book={book.id}
          data-carry={book.id}
          class={[
            'spine',
            selected?.has(book.id) && 'selected',
            out && taken?.book.id === book.id && 'out',
          ]}
          aria-pressed={selected?.has(book.id)}
          style:background-color={look.color}
          style:color={look.ink}
          style:height="{look.height}px"
          style:flex="{full ? look.width : 0} 1 {look.width}px"
          style:min-width="{THINNEST}px"
          style:max-width="{look.width * 1.6}px"
          onclick={(e) => click(book, index, e)}
          onpointerenter={(e) => {
            // A finger opens the book at once, and another book may be carried over this one.
            if (e.pointerType !== 'touch' && !e.buttons) take(book, e.currentTarget);
          }}
          onpointerleave={(e) => putBack(e.relatedTarget)}
          onfocus={(e) => {
            if (e.currentTarget.matches(':focus-visible')) take(book, e.currentTarget);
          }}
          onblur={(e) => putBack(e.relatedTarget)}
          title={[
            $cardTitle(book),
            by,
            book.type !== 'book' && $t(`type_${book.type}`),
            checking && book.to_check && $t('to_check'),
            origins?.get(book.library_id),
          ]
            .filter(Boolean)
            .join(' — ')}
        >
          <span class="card__title">{$cardTitle(book)}</span>
          {#if by}<span class="by">{by}</span>{/if}
        </button>
      {:else}
        <div class="spine" style:flex="1 1 {SPINE}px" aria-hidden="true"></div>
      {/if}
    {/each}
  </div>
{/snippet}

{#if taken}
  {#key taken}
    <TakenBook
      book={taken.book}
      spine={taken.spine}
      room={taken.room}
      selected={selected?.has(taken.book.id) ?? false}
      {back}
      onOut={() => (out = true)}
      onBack={isBack}
      onOpen={() => taken?.button.click()}
      onLeave={putBack}
    />
  {/key}
{/if}

{#if rectangle}<div class="rectangle" style={rectangle.style}></div>{/if}

<!-- The keys act on the books, which are buttons. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
  class={['booklist', browse.mode, tooWide && 'wide', gestures && 'choosable']}
  role={browse.mode === 'list' ? 'table' : 'group'}
  aria-label={$t('books_list')}
  tabindex={gestures ? -1 : undefined}
  bind:this={root}
  onfocusin={onFocusin}
  onkeydown={onKeydown}
  onkeyup={onKeyup}
  aria-rowcount={browse.mode === 'list' ? books.total + 1 : undefined}
  bind:clientWidth={width}
>
  {#if browse.mode === 'list'}
    <div
      class="head row"
      role="row"
      aria-rowindex="1"
      style:grid-template-columns={template}
      style:top={tooWide ? undefined : `${headTop}px`}
      style:min-width="{tooWide ? least : 0}px"
      bind:this={head}
    >
      {@render header('title')}
      {#each shownColumns as column (column)}{@render header(column)}{/each}
    </div>
  {/if}
  <div
    class="all"
    role={browse.mode === 'list' ? 'rowgroup' : undefined}
    style:height="{height}px"
    style:min-width="{tooWide ? least : 0}px"
    bind:this={list}
  >
    <div
      class="shown"
      style:top="{firstLine * step}px"
      style:gap="{layout.gap}px"
      style:grid-auto-rows="{layout.line}px"
      style:grid-template-columns="repeat({browse.mode === 'grid' ? layout.perLine : 1}, minmax(0,
      1fr))"
    >
      {#if browse.mode === 'list'}
        {@render table()}
      {:else if browse.mode === 'shelves'}
        {#each shelves as line (line)}
          {@render shelf(line)}
        {/each}
      {:else}
        {#each places as index (index)}
          {const book = $derived(books.get(index))}
          {#if book}
            <button
              data-book={book.id}
              data-carry={book.id}
              class={['card', isChosen(book, index) && 'selected']}
              aria-pressed={selected?.has(book.id)}
              onclick={(e) => click(book, index, e)}
            >
              <Cover
                bookId={book.id}
                hasCover={book.has_cover}
                alt={$shownTitle(book)}
                title={$cardTitle(book)}
                by={$byline(book)}
              />
              <div class="card__meta">
                <span class="card__title">{$cardTitle(book)}</span>
                <span class="card__authors">{$byline(book)}</span>
                {#if origins}<span class="origin">{origins.get(book.library_id)}</span>{/if}
              </div>
              <span class="badges">
                <TypeBadge type={book.type} />
                {#if checking && book.to_check}<CheckBadge />{/if}
                {@render status(book)}
              </span>
            </button>
          {:else}
            <div class="card" aria-hidden="true"></div>
          {/if}
        {/each}
      {/if}
    </div>
  </div>
</div>

<style>
  .selected {
    outline: 3px solid var(--accent);
    outline-offset: -3px;
  }
  .row.selected {
    background: var(--accent-weak);
  }
  /* More than a colour. */
  .card.selected::after,
  .row.selected .name::before,
  .spine.selected::before {
    content: '✓';
    display: grid;
    flex: none;
    place-items: center;
    width: 1.5rem;
    height: 1.5rem;
    border-radius: 50%;
    background: var(--accent);
    color: var(--accent-ink);
    font-weight: var(--weight-bold);
    line-height: 1;
    writing-mode: horizontal-tb;
  }
  .card.selected::after {
    position: absolute;
    right: var(--space-2);
    bottom: var(--space-2);
    box-shadow: 0 0 0 2px var(--surface);
  }
  .choosable {
    user-select: none;
  }
  .choosable:focus {
    outline: none;
  }
  .rectangle {
    position: fixed;
    z-index: 3;
    border: 1px solid var(--accent);
    background: color-mix(in srgb, var(--accent) 18%, transparent);
    pointer-events: none;
  }

  .all {
    position: relative;
    /* The place is kept here, not by the browser. */
    overflow-anchor: none;
  }
  .shown {
    position: absolute;
    display: grid;
    width: 100%;
  }

  .card {
    position: relative;
    min-width: 0;
    overflow: hidden;
  }
  .card .card__title {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow-wrap: anywhere;
  }
  .card__authors {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .status {
    padding: 0 var(--space-2);
    border-radius: var(--radius-pill);
    background: var(--accent);
    color: var(--accent-ink);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
  .badges .status {
    margin-left: auto;
  }

  .list {
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .wide {
    overflow-x: auto;
  }
  .row {
    position: relative;
    display: grid;
    align-items: center;
    border-bottom: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .row:not(.head):hover {
    background: var(--accent-weak);
  }
  .row > div {
    padding: 0 var(--space-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .wide .row {
    background: var(--surface);
  }
  .wide .row > :first-child {
    position: sticky;
    z-index: 1;
    left: 0;
    background: inherit;
  }
  .row.head {
    z-index: 2;
    background: var(--surface-2);
    border-radius: var(--radius) var(--radius) 0 0;
    font-weight: var(--weight-medium);
  }
  .list:not(.wide) .head {
    position: sticky;
  }
  .head > div {
    padding-block: var(--space-2);
  }
  .head button {
    max-width: 100%;
    padding: 0;
    border: none;
    background: none;
    font: inherit;
  }
  .cell-pages,
  .cell-rating {
    font-variant-numeric: tabular-nums;
  }
  .cell-rating {
    color: var(--star);
  }
  .row .name {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .name :global(.cover) {
    flex: none;
    width: 28px;
    height: 42px;
    padding: 0;
    border-radius: var(--radius-xs);
  }
  .name button {
    padding: 0;
    border: none;
    background: none;
    text-align: left;
    white-space: nowrap;
  }
  /* The whole row opens the book. */
  .name button::after {
    content: '';
    position: absolute;
    inset: 0;
  }

  .shelf {
    display: flex;
    align-items: flex-end;
    gap: var(--space-0);
    padding: 0 var(--space-4);
    border: 1px solid var(--line);
    border-bottom: 10px solid var(--shelf);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    box-shadow: var(--shadow-sm);
  }
  .spine {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-2);
    height: 212px;
    padding: var(--space-2) 0;
    border: none;
    border-radius: var(--radius-xs) var(--radius-xs) 0 0;
    /* Round edges; the middle, where the text is, keeps its colour. */
    background: var(--line) var(--spine-shade);
    font-size: var(--text-xs);
    line-height: var(--leading-tight);
    writing-mode: vertical-rl;
    white-space: nowrap;
  }
  /* Its place stays there, for the pointer too. */
  .spine.out {
    opacity: 0;
  }
  .spine span {
    min-height: 0;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .spine .card__title {
    flex: 0 1 auto;
    font-size: inherit;
  }
  .by {
    flex: 0 1 auto;
    max-height: 40%;
  }
</style>
