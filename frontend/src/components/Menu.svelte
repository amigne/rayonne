<script lang="ts" module>
  export interface MenuItem {
    label: string;
    run?: () => void;
    /** Opens this address in another tab, which does not learn that of Rayonne. */
    href?: string;
    /** For a choice between the items: whether this one is chosen. */
    chosen?: boolean;
  }
</script>

<script lang="ts">
  import type { Snippet } from 'svelte';

  // A button that opens a list of actions, usable with the arrow keys.
  let {
    label,
    items,
    trigger,
    header,
    class: classes = '',
    title,
    start = false,
    up = false,
  }: {
    /** Name of the menu, and of the button if it only shows an icon. */
    label: string;
    items: MenuItem[];
    trigger: Snippet;
    /** Shown above the actions. */
    header?: Snippet;
    class?: string;
    title?: string;
    /** Opens from the left edge of the button, not the right one. */
    start?: boolean;
    /** Opens above the button. */
    up?: boolean;
  } = $props();

  let open = $state(false);
  /** Opens it, for a key of the page. */
  export function show(): void {
    open = true;
  }
  let rootEl = $state<HTMLDivElement>();
  let buttonEl = $state<HTMLButtonElement>();
  let menuEl = $state<HTMLDivElement>();

  function close(): void {
    open = false;
    buttonEl?.focus();
  }

  function run(item: MenuItem): void {
    // A dialog gives the focus back to what had it when it opened: the button.
    close();
    item.run?.();
  }

  const entries = () =>
    Array.from(menuEl?.querySelectorAll<HTMLElement>('[role^="menuitem"]') ?? []);

  $effect(() => {
    if (!open) return;
    const all = entries();
    (all.find((item) => item.getAttribute('aria-checked') === 'true') ?? all[0])?.focus();
    const outside = (e: PointerEvent) => {
      if (!rootEl?.contains(e.target as Node)) open = false;
    };
    document.addEventListener('pointerdown', outside);
    return () => document.removeEventListener('pointerdown', outside);
  });

  function onKeydown(e: KeyboardEvent): void {
    const all = entries();
    const now = all.indexOf(document.activeElement as HTMLElement);
    const to: Record<string, number> = {
      ArrowDown: (now + 1) % all.length,
      ArrowUp: (now - 1 + all.length) % all.length,
      Home: 0,
      End: all.length - 1,
    };
    if (e.key in to) all[to[e.key]]?.focus();
    else if (e.key === 'Escape') close();
    else {
      if (e.key === 'Tab') open = false;
      return;
    }
    e.preventDefault();
  }
</script>

<div class="anchor" bind:this={rootEl}>
  <button
    type="button"
    class={classes}
    bind:this={buttonEl}
    onclick={() => (open = !open)}
    aria-haspopup="menu"
    aria-expanded={open}
    aria-label={label}
    {title}
  >
    {@render trigger()}
  </button>
  {#if open}
    <div class={['menu', start && 'start', up && 'up']}>
      {@render header?.()}
      <div
        class="menu__items"
        role="menu"
        tabindex="-1"
        aria-label={label}
        bind:this={menuEl}
        onkeydown={onKeydown}
      >
        {#each items as item (item.label)}
          {#if item.href}
            <a
              role="menuitem"
              href={item.href}
              target="_blank"
              rel="noopener noreferrer"
              onclick={() => run(item)}
            >
              {item.label}
            </a>
          {:else if item.chosen === undefined}
            <button type="button" role="menuitem" onclick={() => run(item)}>{item.label}</button>
          {:else}
            <button
              type="button"
              role="menuitemradio"
              aria-checked={item.chosen}
              onclick={() => run(item)}
            >
              <span class="mark" aria-hidden="true">{item.chosen ? '✓' : ''}</span>{item.label}
            </button>
          {/if}
        {/each}
      </div>
    </div>
  {/if}
</div>

<style>
  .anchor {
    position: relative;
  }
  .mark {
    display: inline-block;
    width: 1.5em;
  }
  .up {
    top: auto;
    bottom: calc(100% + var(--space-1));
  }
  .start {
    right: auto;
    left: 0;
  }
</style>
