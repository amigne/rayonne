<script lang="ts">
  import type { Snippet } from 'svelte';
  import { focusables } from '../lib/focus';
  import { t } from '../lib/i18n';

  // A chip that opens a small panel, and can be cleared when it is active.
  let {
    label,
    value = '',
    open,
    onToggle,
    onClear,
    children,
  }: {
    label: string;
    /** What is set, if anything: the chip is then active. */
    value?: string;
    open: boolean;
    onToggle: (open: boolean) => void;
    onClear?: () => void;
    children: Snippet;
  } = $props();

  const id = $props.id();
  let root = $state<HTMLElement>();
  let button = $state<HTMLButtonElement>();
  let panel = $state<HTMLElement>();
  /** How far to move the panel to the left, for it to stay on screen. */
  let shift = $state(0);

  function place(): void {
    const left = root?.getBoundingClientRect().left ?? 0;
    const over = left + (panel?.offsetWidth ?? 0) + 8 - document.documentElement.clientWidth;
    shift = Math.max(0, Math.min(over, left - 8));
  }

  $effect(() => {
    // The chip gets wider with a value, and may move to the next line.
    void value;
    if (open && panel) place();
  });

  $effect(() => {
    if (!open || !panel) return;
    focusables(panel)[0]?.focus({ preventScroll: true });
    // Not on click: what is clicked may already be gone from the panel then.
    const outside = (e: PointerEvent) => {
      if (!root?.contains(e.target as Node)) onToggle(false);
    };
    window.addEventListener('resize', place);
    document.addEventListener('pointerdown', outside);
    return () => {
      window.removeEventListener('resize', place);
      document.removeEventListener('pointerdown', outside);
    };
  });

  function onKeydown(e: KeyboardEvent): void {
    if (e.key !== 'Escape' || !open) return;
    button?.focus();
    onToggle(false);
  }
  function onFocusout(e: FocusEvent): void {
    if (open && e.relatedTarget && !root?.contains(e.relatedTarget as Node)) onToggle(false);
  }

  function clear(): void {
    button?.focus();
    onClear?.();
  }
</script>

<svelte:window onkeydown={onKeydown} />

<div class="anchor" bind:this={root} onfocusout={onFocusout}>
  <div class={['chip', value && 'on']}>
    <button
      type="button"
      class="chip__main"
      bind:this={button}
      onclick={() => onToggle(!open)}
      aria-expanded={open}
      aria-controls={open ? id : undefined}
    >
      <span class="text">{label}{value ? `${$t('colon')} ${value}` : ''}</span>
      {#if !value || !onClear}
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 9l6 6 6-6" /></svg>
      {/if}
    </button>
    {#if value && onClear}
      <button
        type="button"
        class="chip__clear"
        onclick={clear}
        aria-label="{$t('remove')} {label}"
        title={$t('remove')}
      >
        <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 7l10 10M17 7L7 17" /></svg>
      </button>
    {/if}
  </div>
  {#if open}
    <div
      class="panel"
      {id}
      role="group"
      aria-label={label}
      style:left="{-shift}px"
      bind:this={panel}
    >
      {@render children()}
    </div>
  {/if}
</div>

<style>
  .anchor {
    position: relative;
    min-width: 0;
  }
  .chip {
    max-width: 100%;
    padding: 0;
  }
  .chip button {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    min-width: 0;
    padding: 0 var(--space-3);
    border: none;
    border-radius: var(--radius-pill);
    background: none;
    color: inherit;
    line-height: inherit;
  }
  .chip button:focus-visible {
    outline-offset: -2px;
  }
  .chip button:active {
    transform: none;
  }
  .chip .chip__clear {
    flex: none;
    padding: 0 var(--space-2);
    margin-left: calc(-1 * var(--space-2));
  }
  .text {
    max-width: 16rem;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  svg {
    flex: none;
    width: 0.9rem;
    height: 0.9rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2.2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .panel {
    position: absolute;
    z-index: 5;
    top: calc(100% + var(--space-2));
    width: max-content;
    min-width: 13rem;
    max-width: min(20rem, calc(100vw - 1rem));
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow-lg);
  }
</style>
