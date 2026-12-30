<script lang="ts">
  import { onDestroy, tick, untrack } from 'svelte';
  import { prefersReducedMotion } from 'svelte/motion';
  import type { BookPages } from '../lib/books.svelte';
  import { browse, place } from '../lib/browse.svelte';
  import { glide, position, speedAt, Tracker, type Glide } from '../lib/glide';
  import { byline, cardTitle, locale, shownTitle, t } from '../lib/i18n';
  import { onResize } from '../lib/steady';
  import CheckBadge from './CheckBadge.svelte';
  import Cover from './Cover.svelte';
  import TypeBadge from './TypeBadge.svelte';

  // Covers standing side by side, the current one facing the user. It scrolls
  // like anything else, so touch and wheels work, but shows no scroll bar; the
  // mouse can also pull it, and throw it. Only the covers in sight are in the page.
  let {
    books,
    origins,
    checking,
    onOpen,
  }: {
    books: BookPages;
    /** Names of the libraries, if they matter. */
    origins: Map<string, string> | null;
    /** Shows which books are to check. */
    checking: boolean;
    onOpen: (bookId: string) => void;
  } = $props();

  let root = $state<HTMLElement | null>(null);
  let width = $state(0);
  let left = $state(0);

  /** Width of a cover, and distance between the middles of two of them. */
  const size = $derived(Math.round(Math.min(230, width * 0.5)));
  const step = $derived(Math.max(1, Math.round(size * 0.42)));
  const inside = (index: number) => Math.min(Math.max(0, index), Math.max(0, books.total - 1));
  const current = $derived(inside(Math.round(left / step)));
  const book = $derived(books.get(current));

  const around = $derived(Math.ceil(width / 2 / step) + 2);
  const first = $derived(inside(current - around));
  const last = $derived(inside(current + around));
  const places = $derived(Array.from({ length: last - first + 1 }, (_, i) => first + i));
  $effect(() => books.show(first, last));

  /** Covers turn as they leave the middle. */
  function pose(index: number): string {
    const side = Math.min(Math.max(-1, index - left / step), 1);
    const turn = prefersReducedMotion.current ? 0 : side * -50;
    const back = Math.abs(side) * size * -0.5;
    return `translateX(${side * size * 0.4}px) perspective(${size * 4}px) translateZ(${back}px) rotateY(${turn}deg)`;
  }

  /** Where the covers are going, until they get there. */
  let target: number | null = null;
  /** What was left to go, in pixels. It only grows if something else scrolls them. */
  let distance = Infinity;
  function approach(): void {
    if (!root || target === null) return;
    const now = Math.abs(root.scrollLeft - target * step);
    if (now > distance + 1) target = null;
    distance = now;
  }
  let settled: ReturnType<typeof setTimeout> | undefined;
  let touched = false;
  /** Called at each move. After the last one, brings a cover to the middle: CSS
   * can only do it with the covers that are in the page. */
  function moving(): void {
    clearTimeout(settled);
    settled = setTimeout(() => {
      if (touched || start || frame || !root || !width) return;
      approach();
      // Browsers may be late to tell that it scrolled: `current` would be out of date,
      // and a movement that seems over may not be.
      const index = inside(target ?? Math.round(root.scrollLeft / step));
      if (Math.abs(root.scrollLeft - index * step) > 1) go(index);
      else {
        target = null;
        pulled = false;
      }
    }, 150);
  }
  function onWheel(): void {
    stop();
    target = null;
  }
  function onTouch(e: TouchEvent): void {
    stop();
    target = null;
    touched = e.touches.length > 0;
    moving();
  }
  onDestroy(() => {
    stop();
    clearTimeout(settled);
  });

  /** The movement that follows a throw, if there is one. */
  let frame = 0;
  /** Covers go past too fast to be seen: those that arrive are not asked for. */
  let rushing = $state(false);
  function throwTo(way: Glide): void {
    const since = performance.now();
    const move = (now: number): void => {
      if (!root) return;
      const elapsed = Math.max(0, now - since);
      rushing = Math.abs(speedAt(way, elapsed)) > step / 100;
      frame = elapsed < way.duration ? requestAnimationFrame(move) : 0;
      root.scrollLeft = position(way, elapsed);
      moving();
    };
    frame = requestAnimationFrame(move);
  }
  function stop(): void {
    cancelAnimationFrame(frame);
    frame = 0;
    rushing = false;
  }

  function go(index: number): void {
    stop();
    target = inside(index);
    distance = Infinity;
    // Going through thousands of covers takes too long.
    const far = Math.abs(target - current) > 20;
    const behavior = far || prefersReducedMotion.current ? 'instant' : 'smooth';
    root?.scrollTo({ left: target * step, behavior });
    moving();
  }

  /** Looks at what is on screen, and remembers it. */
  let placed = $state.raw<{ books: BookPages; step: number }>();
  function look(): void {
    if (!root || !placed) return;
    left = root.scrollLeft;
    approach();
    moving();
    remember();
  }
  function remember(): void {
    // Seen from the top: other modes have the toolbar above them there.
    const bar = document.querySelector<HTMLElement>('.appbar')?.offsetHeight ?? 0;
    const above = Math.min(0, bar - (root?.getBoundingClientRect().top ?? 0));
    place.current = { index: current, offset: current ? 0 : above, page: window.scrollY };
  }
  $effect(() => {
    if (!width || (placed?.books === books && placed.step === step)) return;
    void untrack(async () => {
      // The covers may still have the width they had before.
      await tick();
      if (!root || (placed?.books === books && placed.step === step)) return;
      if (!placed) root.scrollIntoView({ block: 'nearest' });
      stop();
      placed = { books, step };
      root.scrollLeft = inside(place.current?.index ?? 0) * step;
      left = root.scrollLeft;
      lookUp();
      remember();
    });
  });

  /** Where the covers were in the window. */
  let top = 0;
  function lookUp(): void {
    top = root?.getBoundingClientRect().top ?? 0;
  }
  /** Suggestions that come above must not push away the covers that one is going through. */
  function hold(): void {
    if (!root) return;
    const by = root.getBoundingClientRect().top - top;
    if (placed && current > 0) window.scrollBy({ top: by, behavior: 'instant' });
    lookUp();
  }
  $effect(() => (root ? onResize(root, hold) : undefined));

  const keys: Record<string, (index: number) => number> = {
    ArrowLeft: (index) => index - 1,
    ArrowRight: (index) => index + 1,
    PageUp: (index) => index - 10,
    PageDown: (index) => index + 10,
    Home: () => 0,
    End: () => books.total - 1,
  };
  function onKey(e: KeyboardEvent): void {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    if (e.key in keys) go(keys[e.key](target ?? current));
    else if (e.key !== 'Enter' && e.key !== ' ') return;
    else if (book) onOpen(book.id);
    e.preventDefault();
  }

  // Pulling with the mouse; fingers scroll without help.
  let start: { x: number; left: number } | null = null;
  let pulled = $state(false);
  let pointer = new Tracker();
  function onDown(e: PointerEvent): void {
    if (e.pointerType !== 'mouse' || e.button !== 0 || !root) return;
    // Catches it, also while it goes to the nearest cover: this is not a click on one.
    if (frame || pulled) {
      stop();
      target = null;
      root.scrollTo({ left: root.scrollLeft, behavior: 'instant' });
      pulled = true;
      root.setPointerCapture(e.pointerId);
    }
    start = { x: e.clientX, left: root.scrollLeft };
    pointer = new Tracker();
    pointer.add(-e.clientX, e.timeStamp);
  }
  function onMove(e: PointerEvent): void {
    if (!start || !root) return;
    pointer.add(-e.clientX, e.timeStamp);
    const by = e.clientX - start.x;
    if (!pulled && Math.abs(by) < 5) return;
    if (!pulled) root.setPointerCapture(e.pointerId);
    pulled = true;
    root.scrollLeft = start.left - by;
    moving();
  }
  function onUp(e: PointerEvent): void {
    if (start && pulled && root) {
      const speed = e.type === 'pointerup' ? pointer.speed(e.timeStamp) : 0;
      const inertia = prefersReducedMotion.current ? 0 : browse.inertia;
      const way = glide(root.scrollLeft, speed, inertia, step, inside(Infinity) * step);
      if (way) throwTo(way);
      else go(Math.round(root.scrollLeft / step));
    }
    start = null;
  }
  function onClick(e: MouseEvent): void {
    const cover = (e.target as Element).closest<HTMLElement>('[data-index]');
    if (pulled || !cover) return;
    const index = Number(cover.dataset.index);
    if (index !== current) go(index);
    else if (book) onOpen(book.id);
  }

  const number = $derived(new Intl.NumberFormat($locale));
</script>

<svelte:window onscroll={lookUp} onresize={hold} />

<div class="booklist carousel">
  <div
    class={['covers', pulled && 'pulled']}
    role="listbox"
    aria-orientation="horizontal"
    aria-label={$t('view_carousel')}
    aria-activedescendant={`cover-${current}`}
    tabindex="0"
    bind:this={root}
    bind:clientWidth={width}
    onscroll={look}
    onkeydown={onKey}
    onpointerdown={onDown}
    onpointermove={onMove}
    onpointerup={onUp}
    onpointercancel={onUp}
    ontouchstart={onTouch}
    ontouchend={onTouch}
    ontouchcancel={onTouch}
    onwheel={onWheel}
    ondragstart={(e) => e.preventDefault()}
    onclick={onClick}
  >
    <div class="all" style="width: {(books.total - 1) * step + width}px; height: {size * 1.5}px">
      {#each places as index (index)}
        {const item = $derived(books.get(index))}
        <div
          class="slot"
          style="left: {width / 2 + index * step - size / 2}px; width: {size}px;
                 z-index: {1000 - Math.round(Math.abs(index - left / step) * 10)}"
        >
          <div
            class="turning"
            id="cover-{index}"
            data-index={index}
            role="option"
            aria-selected={index === current}
            aria-label={item && $shownTitle(item)}
            aria-posinset={index + 1}
            aria-setsize={books.total}
            style:transform={pose(index)}
          >
            {#if item}
              <Cover
                bookId={item.id}
                hasCover={item.has_cover}
                alt={$shownTitle(item)}
                title={$cardTitle(item)}
                by={$byline(item)}
                wait={rushing}
              />
            {:else}
              <div class="cover"></div>
            {/if}
          </div>
        </div>
      {/each}
    </div>
  </div>

  <div class="caption">
    <button
      onclick={() => go((target ?? current) - 1)}
      disabled={current === 0}
      aria-label={$t('prev')}
    >
      ‹
    </button>
    <div class="book">
      {#if book}
        <button class="title card__title" onclick={() => onOpen(book.id)}>
          {$cardTitle(book)}
        </button>
        <span class="muted">{$byline(book)}</span>
        <TypeBadge type={book.type} />
        {#if checking && book.to_check}<CheckBadge />{/if}
        {#if origins}<span class="origin">{origins.get(book.library_id)}</span>{/if}
      {/if}
      <span class="muted small">
        {number.format(current + 1)} / {number.format(books.total)}
        {#if book && book.status !== 'unread'}· {$t(`status_${book.status}`)}{/if}
      </span>
    </div>
    <button
      onclick={() => go((target ?? current) + 1)}
      disabled={current >= books.total - 1}
      aria-label={$t('next')}
    >
      ›
    </button>
  </div>
</div>

<style>
  .covers {
    /* The covers are stacked among themselves, not above menus and panels. */
    isolation: isolate;
    padding: var(--space-3) 0;
    overflow: auto hidden;
    scrollbar-width: none;
    cursor: grab;
    user-select: none;
  }
  /* Safari before 18.2. */
  .covers::-webkit-scrollbar {
    display: none;
  }
  .pulled {
    cursor: grabbing;
  }
  .all {
    position: relative;
  }
  .slot {
    position: absolute;
    top: 0;
    /* The covers in front of it are elsewhere: only what is seen can be clicked. */
    pointer-events: none;
  }
  .turning {
    pointer-events: auto;
  }
  .turning :global(.cover) {
    display: flex;
    box-shadow: var(--shadow-lg);
  }
  .caption {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-3);
  }
  .book {
    display: flex;
    flex-direction: column;
    align-items: center;
    flex: 0 1 24rem;
    /* Two lines of title and the rest: what is below does not move. */
    min-height: 7.5rem;
    min-width: 0;
    text-align: center;
    overflow-wrap: anywhere;
  }
  .title {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    padding: 0;
    border: none;
    background: none;
    font-size: var(--text-lg);
  }
  .small {
    font-size: var(--text-sm);
  }
</style>
