<script lang="ts">
  import { browse, columns, COVER_SIZES } from '../lib/browse.svelte';
  import { t } from '../lib/i18n';
  import Popover from './Popover.svelte';

  // What can be adjusted in the current mode.
  let open = $state(false);
</script>

{#if browse.mode === 'list' || browse.mode === 'grid'}
  <Popover
    label={$t(browse.mode === 'list' ? 'columns' : 'density')}
    {open}
    onToggle={(now) => (open = now)}
  >
    {#if browse.mode === 'list'}
      <div class="columns">
        {#each columns as column (column)}
          <label>
            <input type="checkbox" value={column} bind:group={browse.columns} />
            {$t(`column_${column}`)}
          </label>
        {/each}
      </div>
    {:else}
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
  </Popover>
{/if}

<style>
  .columns {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  label {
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
