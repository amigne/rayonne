<script lang="ts">
  import { inkOn, plainColor, titleFit } from '../lib/looks';

  // A cover for a book that has none. It is drawn each time, so that it always has the
  // title and the authors of the book, and it is never stored.
  let {
    id,
    title,
    by = '',
    alt,
  }: { id: string; title: string; by?: string; alt: string } = $props();

  const color = $derived(plainColor(id));
  /** Long titles, and those with long words, are written smaller. */
  const fit = $derived(titleFit(title));
</script>

<div
  class="cover made"
  role={alt ? 'img' : undefined}
  aria-label={alt || undefined}
  aria-hidden={alt ? undefined : 'true'}
  style:background-color={color}
  style:color={inkOn(color)}
>
  <div class="page">
    <span
      class="name"
      dir="auto"
      style:font-size="{fit.size}cqw"
      style:-webkit-line-clamp={fit.lines}
    >
      {title}
    </span>
    {#if by}<span class="by" dir="auto">{by}</span>{/if}
  </div>
</div>

<style>
  .made {
    container-type: size;
    overflow: hidden;
    font-family: var(--font-serif);
    text-align: center;
  }
  /* Sizes follow that of the cover. */
  .page {
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: 4cqh;
    box-sizing: border-box;
    height: calc(100% - 6cqw);
    margin: 3cqw;
    padding: 9cqh 5cqw 7cqh;
    border: max(1px, 0.6cqw) solid color-mix(in srgb, currentColor 45%, transparent);
  }
  span {
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    overflow-wrap: anywhere;
    hyphens: auto;
  }
  .name {
    font-weight: var(--weight-medium);
    line-height: 1.2;
  }
  .by {
    -webkit-line-clamp: 2;
    line-clamp: 2;
    font-size: 7.5cqw;
    line-height: 1.3;
  }
  /* In a list, only the colour can be told apart. */
  @container (max-width: 60px) {
    .page > * {
      visibility: hidden;
    }
  }
</style>
