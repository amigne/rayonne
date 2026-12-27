<script lang="ts">
  import type { Library } from '../lib/browse.svelte';
  import { t } from '../lib/i18n';
  import { RIGHTS, type Right } from '../lib/tokens';

  // The rights and the libraries of an API token, to choose or to reduce.
  let {
    rights = $bindable(),
    chosen = $bindable(),
    libraries,
    allowed = RIGHTS,
  }: {
    rights: Right[];
    /** Null for all of them. */
    chosen: string[] | null;
    /** Those that can be chosen. */
    libraries: Library[];
    allowed?: readonly Right[];
  } = $props();

  function toggle<T>(list: T[], item: T): T[] {
    return list.includes(item) ? list.filter((other) => other !== item) : [...list, item];
  }
</script>

<fieldset>
  <legend>{$t('token_rights')}</legend>
  {#each RIGHTS.filter((right) => allowed.includes(right)) as right (right)}
    <label>
      <input
        type="checkbox"
        checked={rights.includes(right)}
        onchange={() => (rights = toggle(rights, right))}
      />
      <span class={right === 'delete' ? 'danger' : ''}>{$t(`token_right_${right}`)}</span>
    </label>
  {/each}
  {#if rights.includes('read_online') && !rights.includes('download')}
    <p class="muted">{$t('token_read_online_hint')}</p>
  {/if}
</fieldset>

{#if libraries.length > 1}
  <fieldset>
    <legend>{$t('token_libraries')}</legend>
    <label>
      <input
        type="checkbox"
        checked={chosen === null}
        onchange={() => (chosen = chosen === null ? [] : null)}
      />
      {$t('token_all_libraries')}
    </label>
    {#if chosen}
      {#each libraries as library (library.id)}
        <label class="one">
          <input
            type="checkbox"
            checked={chosen.includes(library.id)}
            onchange={() => (chosen = toggle(chosen ?? [], library.id))}
          />
          {library.name}
        </label>
      {/each}
    {/if}
  </fieldset>
{/if}

<style>
  fieldset {
    margin: 0 0 var(--space-3);
    padding: 0;
    border: none;
  }
  legend {
    margin-bottom: var(--space-1);
    padding: 0;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  label {
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
  }
  .one {
    margin-left: var(--space-4);
  }
  input {
    flex: none;
    width: auto;
  }
  .danger {
    color: var(--danger);
  }
  p {
    margin: var(--space-1) 0 0;
    font-size: var(--text-sm);
  }
</style>
