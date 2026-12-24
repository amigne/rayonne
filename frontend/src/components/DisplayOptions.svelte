<script lang="ts">
  import { browse, columns, COVER_SIZES } from '../lib/browse.svelte';
  import { t } from '../lib/i18n';

  // What can be adjusted in the current mode.
  let menu = $state<HTMLDetailsElement>();

  /** How far to move the menu to the left, for it to stay on screen. */
  let shift = $state(0);
  function place(): void {
    const right = menu?.lastElementChild?.getBoundingClientRect().right ?? 0;
    shift = menu?.open ? Math.max(0, right + shift + 8 - document.body.clientWidth) : 0;
  }

  function closeOutside(e: Event): void {
    if (menu?.open && !menu.contains(e.target as Node)) menu.open = false;
  }
  function closeOnEscape(e: KeyboardEvent): void {
    if (e.key !== 'Escape' || !menu?.open) return;
    menu.open = false;
    menu.querySelector('summary')?.focus();
  }
</script>

<svelte:window onclick={closeOutside} onkeydown={closeOnEscape} />

{#if browse.mode === 'list'}
  <details bind:this={menu} ontoggle={place}>
    <summary>{$t('columns')}</summary>
    <div class="menu" style:left="{-shift}px">
      {#each columns as column (column)}
        <label>
          <input type="checkbox" value={column} bind:group={browse.columns} />
          {$t(`column_${column}`)}
        </label>
      {/each}
    </div>
  </details>
{:else if browse.mode === 'grid'}
  <label class="size">
    <span>{$t('cover_size')}</span>
    <input
      type="range"
      min={COVER_SIZES.min}
      max={COVER_SIZES.max}
      step="10"
      bind:value={browse.coverSize}
    />
  </label>
{/if}

<style>
  details {
    position: relative;
  }
  summary {
    padding: var(--space-2) var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
    background: var(--surface);
    cursor: pointer;
  }
  .menu {
    position: absolute;
    z-index: 5;
    top: calc(100% + var(--space-1));
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow-lg);
    white-space: nowrap;
  }
  .menu label,
  .size {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .size span {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .size input {
    width: 8rem;
    padding: 0;
  }
</style>
