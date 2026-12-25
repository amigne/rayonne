<script lang="ts">
  import type { Snippet } from 'svelte';

  // Goes around a `<select class="chip">`, with the same arrow as the filters:
  // the one of the browser is elsewhere and looks different.
  let { children }: { children: Snippet } = $props();
</script>

<span class="around">
  {@render children()}
  <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 9l6 6 6-6" /></svg>
</span>

<style>
  .around {
    --arrow: 0.9rem;
    position: relative;
    display: inline-flex;
    min-width: 0;
    color: var(--muted);
  }
  .around:has(:global(select.on)) {
    color: var(--accent);
  }
  .around > :global(select.chip) {
    appearance: none;
    padding-right: calc(var(--space-3) + var(--arrow) + var(--space-1));
    text-overflow: ellipsis;
  }
  svg {
    position: absolute;
    top: calc(50% - var(--arrow) / 2);
    right: calc(var(--space-3) + 1px);
    width: var(--arrow);
    height: var(--arrow);
    fill: none;
    stroke: currentColor;
    stroke-width: 2.2;
    stroke-linecap: round;
    stroke-linejoin: round;
    /* A click on it opens the list. */
    pointer-events: none;
  }
</style>
