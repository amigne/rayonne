<script lang="ts">
  import { browse, columns, COVER_SIZES, type ViewMode } from '../lib/browse.svelte';
  import { INERTIA } from '../lib/glide';
  import { t } from '../lib/i18n';
  import Popover from './Popover.svelte';

  // What can be adjusted in the current mode.
  let open = $state(false);
  const names: Partial<Record<ViewMode, string>> = {
    list: 'columns',
    grid: 'density',
    carousel: 'inertia',
  };
</script>

{#if browse.mode in names}
  <Popover label={$t(names[browse.mode] ?? '')} {open} onToggle={(now) => (open = now)}>
    {#if browse.mode === 'list'}
      <div class="columns">
        {#each columns as column (column)}
          <label>
            <input type="checkbox" value={column} bind:group={browse.columns} />
            {$t(`column_${column}`)}
          </label>
        {/each}
      </div>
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
    {:else}
      <div class="size">
        <span>{$t('inertia_none')}</span>
        <input
          type="range"
          aria-label={$t('inertia')}
          title={$t('inertia_hint')}
          min={INERTIA.min}
          max={INERTIA.max}
          step="10"
          bind:value={browse.inertia}
        />
        <span>{$t('inertia_long')}</span>
      </div>
    {/if}
  </Popover>
{/if}

<style>
  .columns {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  label,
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
    flex: 1;
    min-width: 0;
    padding: 0;
    accent-color: var(--accent);
  }
</style>
