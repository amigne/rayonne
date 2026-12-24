<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { browse, place, type ViewMode } from '../lib/browse.svelte';
  import type { BookPages } from '../lib/books.svelte';
  import { locale, t } from '../lib/i18n';
  import Cover from './Cover.svelte';

  // Shows a list of any length. Only the books on screen, and a few around, are in
  // the page: their sizes are known, so that the others only take up space.
  let {
    books,
    origins,
    onOpen,
  }: {
    books: BookPages;
    /** Names of the libraries, if they matter. */
    origins: Map<string, string> | null;
    onOpen: (bookId: string) => void;
  } = $props();

  interface Layout {
    horizontal: boolean;
    /** Books side by side in a line, which is a column if the list is horizontal. */
    perLine: number;
    /** Size of a line in the direction of the scrolling, without and with the gap. */
    line: number;
    step: number;
    /** Size of the list in the other direction, when it is horizontal. */
    height: number;
    gap: number;
  }

  const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
  const spineColors = ['#6d4c41', '#455a64', '#5d4037', '#37474f', '#4e342e', '#263238', '#795548'];

  let root = $state<HTMLElement | null>(null);
  let width = $state(0);
  /** What is on screen, from the start of the list. */
  let position = $state(0);
  let viewport = $state(0);

  /** Height of a card: its cover, two lines of title, the authors and the library. */
  const cardHeight = (cardWidth: number) =>
    (cardWidth - rem - 2) * 1.5 + (origins ? 7.1 : 5.6) * rem;

  const layout = $derived.by((): Layout => {
    const grid = (column: number, line: (width: number) => number, gap: number): Layout => {
      const perLine = Math.max(1, Math.floor((width + gap) / (column + gap)));
      const height = line((width - gap * (perLine - 1)) / perLine);
      return { horizontal: false, perLine, line: height, step: height + gap, height: 0, gap };
    };
    switch (browse.mode) {
      case 'list':
        return { ...grid(width, () => 5.25 * rem, 0.5 * rem), perLine: 1 };
      case 'grid':
        return grid(150, cardHeight, rem);
      case 'shelves':
        return grid(34, () => 246, 3);
      case 'carousel':
        return {
          horizontal: true,
          perLine: 1,
          line: 150,
          step: 150 + rem,
          height: cardHeight(150),
          gap: rem,
        };
    }
  });

  const lines = $derived(Math.ceil(books.total / layout.perLine));
  const firstLine = $derived(Math.max(0, Math.floor(position / layout.step) - 2));
  const lastLine = $derived(Math.ceil((position + viewport) / layout.step) + 2);
  const first = $derived(Math.min(firstLine * layout.perLine, Math.max(0, books.total - 1)));
  const last = $derived(Math.min(books.total, lastLine * layout.perLine) - 1);
  const places = $derived(Array.from({ length: Math.max(0, last - first + 1) }, (_, i) => first + i));

  /** Height of the bar that stays above the page. */
  const barHeight = () => document.querySelector<HTMLElement>('.appbar')?.offsetHeight ?? 0;

  /** Looks at what is on screen, and remembers it. */
  function look(): void {
    // Not laid out yet: the scrolling is not the user's.
    if (!root || !shown) return;
    if (layout.horizontal) {
      position = root.scrollLeft;
      viewport = root.clientWidth;
    } else {
      position = barHeight() - root.getBoundingClientRect().top;
      viewport = window.innerHeight - barHeight();
    }
    const line = Math.min(Math.max(0, Math.floor(position / layout.step)), Math.max(0, lines - 1));
    const start = line * layout.perLine;
    // The same book as before, as long as it is in this line: taking the first one
    // would go a little further back each time the layout changes.
    const index = place.current?.index ?? 0;
    place.current = {
      index: index >= start && index < start + layout.perLine ? index : start,
      offset: position - line * layout.step,
      page: window.scrollY,
    };
  }

  /** Goes back to the place that was on screen, exactly if the layout is the same. */
  function restore(exactly: boolean): void {
    const at = place.current;
    if (!root) return;
    const line = Math.floor((at?.index ?? 0) / layout.perLine);
    const offset = exactly ? (at?.offset ?? 0) : 0;
    if (layout.horizontal) {
      if (at && exactly) window.scrollTo(0, at.page);
      root.scrollLeft = line * layout.step + offset;
    } else if (at && (exactly || at.index > 0)) {
      const top = root.getBoundingClientRect().top + window.scrollY - barHeight();
      window.scrollTo(0, top + line * layout.step + offset);
    }
  }

  // Layout and books on screen.
  let shown = '';
  let shownMode: ViewMode | undefined;
  let shownBooks: BookPages | undefined;
  $effect(() => {
    const now = `${browse.mode} ${layout.perLine} ${layout.step}`;
    if (!width || (now === shown && books === shownBooks)) return;
    const exactly = !shown || (books !== shownBooks && browse.mode === shownMode);
    shown = now;
    shownMode = browse.mode;
    shownBooks = books;
    untrack(() => {
      restore(exactly);
      look();
    });
  });

  // Loads what comes on screen, and as much before and after. Not at every step:
  // dragging the scroll bar goes through thousands of books.
  let timer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    // Read here to run again when they change.
    void [first, last, books, books.total];
    timer ??= setTimeout(() => {
      timer = undefined;
      const margin = last - first;
      void books.load(first - margin, Math.min(last + margin, books.total - 1));
    }, 100);
  });
  onDestroy(() => clearTimeout(timer));

  const number = $derived(new Intl.NumberFormat($locale, { maximumFractionDigits: 1 }));
</script>

<svelte:window onscroll={look} onresize={look} />

<div
  class={['booklist', browse.mode, layout.horizontal && 'horizontal']}
  bind:this={root}
  bind:clientWidth={width}
  onscroll={look}
>
  <div
    class="all"
    style={layout.horizontal
      ? `width: ${lines * layout.step - layout.gap}px; height: ${layout.height}px`
      : `height: ${lines * layout.step - layout.gap}px`}
  >
    <div
      class="shown"
      style:gap="{layout.gap}px"
      style={layout.horizontal
        ? `left: ${firstLine * layout.step}px; height: 100%; grid-auto-flow: column; grid-auto-columns: ${layout.line}px`
        : `top: ${firstLine * layout.step}px; width: 100%; grid-auto-rows: ${layout.line}px;
           grid-template-columns: repeat(${layout.perLine}, ${browse.mode === 'shelves' ? '34px' : 'minmax(0, 1fr)'})`}
    >
      {#each places as index (index)}
        {const book = $derived(books.get(index))}
        {#if !book}
          <div class={browse.mode === 'shelves' ? 'spine' : 'card'} aria-hidden="true"></div>
        {:else if browse.mode === 'shelves'}
          <button
            class="spine"
            style:background={spineColors[index % spineColors.length]}
            style:height="{150 + ((book.title.length * 7) % 90)}px"
            onclick={() => onOpen(book.id)}
            title={origins ? `${book.title} (${origins.get(book.library_id)})` : book.title}
          >
            <span>{book.title}</span>
          </button>
        {:else}
          <button class="card" onclick={() => onOpen(book.id)}>
            <Cover bookId={book.id} hasCover={book.has_cover} alt={book.title} />
            <div class="card__meta">
              <span class="card__title">{book.title}</span>
              <span class="card__authors">{book.authors.join(', ')}</span>
              {#if origins && browse.mode !== 'list'}
                <span class="origin">{origins.get(book.library_id)}</span>
              {/if}
            </div>
            {#if origins && browse.mode === 'list'}
              <span class="origin">{origins.get(book.library_id)}</span>
            {/if}
            {#if browse.mode === 'list' && book.rating !== null}
              <span class="rating" title={$t('rating')}>★ {number.format(book.rating)}</span>
            {/if}
            {#if book.status !== 'unread'}
              <span class="status">{$t(`status_${book.status}`)}</span>
            {/if}
          </button>
        {/if}
      {/each}
    </div>
  </div>
</div>

<style>
  .horizontal {
    overflow-x: auto;
    padding-bottom: var(--space-2);
  }
  .all {
    position: relative;
    /* The place is kept here, not by the browser. */
    overflow-anchor: none;
  }
  .shown {
    position: absolute;
    display: grid;
  }
  .card {
    position: relative;
    min-width: 0;
    overflow: hidden;
  }
  .card__title {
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
  .grid .status,
  .carousel .status {
    position: absolute;
    top: var(--space-3);
    right: var(--space-3);
  }
  .list .card {
    flex-direction: row;
    align-items: center;
    gap: var(--space-3);
    text-align: left;
  }
  .list .card :global(.cover) {
    flex: none;
    width: 44px;
    height: 64px;
    padding: 0;
    overflow: hidden;
  }
  .list .card__meta {
    flex: 1;
  }
  .list .origin {
    max-width: 30%;
  }
  .rating {
    color: var(--star);
    white-space: nowrap;
  }
  .shelves .shown {
    align-items: end;
  }
  .shelves {
    padding: 0 var(--space-4);
    background: var(--surface-2);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow-sm);
  }
</style>
