<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import type { Book } from '../lib/books.svelte';
  import { covers } from '../lib/covers';
  import { byline, cardTitle, shownTitle } from '../lib/i18n';
  import { spine as look } from '../lib/looks';
  import { coverBox, type Box } from '../lib/taken';
  import Cover from './Cover.svelte';

  // A book out of its shelf, that turns from its spine to its cover. It is drawn over
  // the page, so that nothing else moves, and its place on the shelf stays empty.
  let {
    book,
    spine,
    room,
    selected,
    back,
    onOut,
    onBack,
    onOpen,
    onLeave,
  }: {
    book: Book;
    /** Where the spine is in the window, and where the cover may be. */
    spine: Box;
    room: Box;
    selected: boolean;
    /** The book returns to its place, then `onBack` is called. */
    back: boolean;
    /** The book has left its place. */
    onOut: () => void;
    onBack: () => void;
    onOpen: () => void;
    onLeave: (to: EventTarget | null) => void;
  } = $props();

  /** Of the way out, and of the way back. */
  const DURATION = 480;
  /** After the end of the way back, the book is there even if the browser does not tell it. */
  const LATE = 100;

  const { color, ink } = untrack(() => look(book));
  // The place of the shelf is only measured once.
  const cover = untrack(() => coverBox(spine, room));
  const from = untrack(() => spine);
  /** The book is drawn at the size of its cover, then made as small as its spine. */
  const scale = from.height / cover.height;
  const thickness = from.width / scale;

  // It is there already, unless it takes too long: it is then shown when it arrives.
  let image = $state(untrack(() => covers.get(book.id)));
  untrack(() => {
    if (book.has_cover) void covers.first(book.id).then((url) => (image = url));
    const { id } = book;
    onDestroy(() => covers.release(id));
  });

  let box = $state<HTMLElement>();
  let turning: Animation | undefined;

  $effect(() => {
    if (!box) return;
    const x = from.left + from.width / 2 - (cover.left + cover.width / 2);
    const y = from.top + from.height / 2 - (cover.top + cover.height / 2);
    // Its spine is in front: the middle of the book is behind the shelf.
    const depth = -cover.width / 2;
    const at = (dx: number, dy: number, s: number, turn: number, z: number) =>
      `translate3d(${dx}px, ${dy}px, 0) scale(${s}) rotateY(${turn}deg) ` +
      // The face that is seen is in the plane of the page: the spine is at the front of
      // the book, and the cover on its side.
      `translate3d(${z === 0 ? thickness / -2 : 0}px, 0, ${z}px)`;
    const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
    turning = box.animate(
      [
        { transform: at(x, y, scale, 0, depth), easing: 'ease-out' },
        { transform: at(x, y - 18, scale * 1.06, 0, depth), offset: 0.3, easing: 'ease-in-out' },
        { transform: at(0, 0, 1, -90, 0) },
      ],
      { duration: still ? 0 : DURATION, fill: 'both' },
    );
    untrack(onOut);
    return () => turning?.cancel();
  });

  $effect(() => {
    if (!back || !turning) return;
    const animation = turning;
    // It has not moved yet, or never does.
    if (!Number(animation.currentTime)) {
      untrack(onBack);
      return;
    }
    // Backwards from where it is, even in the middle of its way. Firefox needs it to be
    // paused and told where it is: once over, it would otherwise end at once.
    const { currentTime } = animation;
    animation.pause();
    animation.playbackRate = -1;
    animation.currentTime = currentTime;
    animation.play();
    animation.finished.then(onBack).catch(() => {
      /* removed before the end */
    });
    // Chromium sometimes does not tell the end while nothing else moves in the page.
    const late = setTimeout(onBack, Number(currentTime) + LATE);
    return () => clearTimeout(late);
  });
</script>

<!-- What is behind can be used with the keyboard; this is only for the pointer. -->
<div
  class="taken"
  data-carry={book.id}
  aria-hidden="true"
  style:left="{cover.left}px"
  style:top="{cover.top}px"
  style:width="{cover.width}px"
  style:height="{cover.height}px"
  style:--thickness="{thickness}px"
  style:--depth="{cover.width}px"
  onmousedown={(e) => e.preventDefault()}
  onclick={onOpen}
  onpointerleave={(e) => onLeave(e.relatedTarget)}
>
  <div class="book" bind:this={box}>
    <div class="side" style:background-color={color} style:color={ink}>
      <span>{$shownTitle(book)}</span>
    </div>
    <div class={['front', selected && 'selected']} style:background-color={color}>
      <Cover
        bookId={book.id}
        hasCover={book.has_cover}
        alt={$shownTitle(book)}
        title={$cardTitle(book)}
        by={$byline(book)}
        loaded={image}
      />
    </div>
  </div>
</div>

<style>
  .taken {
    position: fixed;
    /* Above the page and its footer, below what opens over them. */
    z-index: 5;
    perspective: 1100px;
    cursor: pointer;
  }
  .book {
    position: absolute;
    inset: 0;
    transform-style: preserve-3d;
    will-change: transform;
  }
  .side,
  .front {
    position: absolute;
    top: 0;
    height: 100%;
    backface-visibility: hidden;
  }
  .side {
    left: calc(50% - var(--thickness) / 2);
    width: var(--thickness);
    transform: translateZ(calc(var(--depth) / 2));
    padding: var(--space-2) 0;
    border-radius: var(--radius-xs) var(--radius-xs) 0 0;
    background-image: var(--spine-shade);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    line-height: var(--thickness);
    writing-mode: vertical-rl;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .front {
    left: 0;
    width: 100%;
    transform: rotateY(90deg) translateZ(calc(var(--thickness) / 2));
    border-radius: var(--radius-sm);
    box-shadow: var(--shadow-lg);
  }
  .front :global(.cover) {
    display: block;
    height: 100%;
    box-shadow: none;
  }
  .front :global(.cover--empty) {
    display: flex;
  }
  .selected {
    outline: 3px solid var(--accent);
  }
</style>
