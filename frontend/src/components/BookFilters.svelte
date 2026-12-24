<script lang="ts">
  import { api } from '../lib/api';
  import { browse, type Status } from '../lib/browse.svelte';
  import { languageName, locale, t } from '../lib/i18n';
  import ListInput from './ListInput.svelte';

  let { libraryId }: { libraryId: string } = $props();

  const id = $props.id();
  const statuses: Status[] = ['unread', 'reading', 'read'];
  const names = [
    { filter: 'author', field: 'authors' },
    { filter: 'series', field: 'series' },
    { filter: 'tag', field: 'tags' },
    { filter: 'publisher', field: 'publishers' },
  ] as const;

  function toggled<T>(values: T[], value: T): T[] {
    return values.includes(value) ? values.filter((v) => v !== value) : [...values, value];
  }

  // The few values there are, to choose from.
  let languages = $state<string[]>([]);
  let formats = $state<string[]>([]);
  /** Codes by name of language: books may have "fr" or "fra". */
  const languageCodes = $derived(
    Map.groupBy(languages, (code) => languageName(code, $locale)) as Map<string, string[]>,
  );
  $effect(() => {
    const library = libraryId;
    for (const field of ['languages', 'formats']) {
      api.suggestions(library, field, '').then(
        ({ values }) => {
          if (library !== libraryId) return;
          if (field === 'languages') languages = values;
          else formats = values;
        },
        () => {},
      );
    }
  });
</script>

{#snippet choices<T extends string>(
  label: string,
  values: T[],
  name: (value: T) => string,
  chosen: T[],
  choose: (values: T[]) => void,
)}
  {#if values.length}
    <fieldset>
      <legend>{label}</legend>
      {#each values as value (value)}
        <label>
          <!-- `bind:group` does not work in a snippet. -->
          <input
            type="checkbox"
            checked={chosen.includes(value)}
            onchange={() => choose(toggled(chosen, value))}
          />{name(value)}
        </label>
      {/each}
    </fieldset>
  {/if}
{/snippet}

<div class="filters" role="group" aria-label={$t('filters')}>
  {#each names as { filter, field } (filter)}
    <ListInput
      label={$t(field)}
      bind:values={browse.filters[filter]}
      suggest={async (text) => (await api.suggestions(libraryId, field, text)).values}
      known
    />
  {/each}
  {@render choices(
    $t('reading_status'),
    statuses,
    (status) => $t(`status_${status}`),
    browse.filters.status,
    (values) => (browse.filters.status = values),
  )}
  {@render choices(
    $t('languages'),
    [...languageCodes.keys()],
    (language) => language,
    [...languageCodes.keys()].filter((name) =>
      languageCodes.get(name)!.some((code) => browse.filters.language.includes(code)),
    ),
    (names) => (browse.filters.language = names.flatMap((name) => languageCodes.get(name)!)),
  )}
  {@render choices(
    $t('formats'),
    formats,
    (format) => format,
    browse.filters.format,
    (values) => (browse.filters.format = values),
  )}
  <div class="field">
    <label for="{id}-rating">{$t('rating')}</label>
    <select id="{id}-rating" bind:value={browse.filters.rating}>
      <option value="">{$t('any_rating')}</option>
      {#each ['1', '2', '3', '4', '5'] as stars (stars)}
        <option value={stars}>{'★'.repeat(Number(stars))}{stars === '5' ? '' : ` ${$t('and_more')}`}</option>
      {/each}
    </select>
  </div>
  <div class="field">
    <label for="{id}-from">{$t('added_from')}</label>
    <input id="{id}-from" type="date" bind:value={browse.filters.from} max={browse.filters.to} />
  </div>
  <div class="field">
    <label for="{id}-to">{$t('added_to')}</label>
    <input id="{id}-to" type="date" bind:value={browse.filters.to} min={browse.filters.from} />
  </div>
</div>

<style>
  .filters {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
    gap: var(--space-4);
    align-items: start;
    margin-bottom: var(--space-4);
    padding: var(--space-4);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
  }
  .field label,
  legend {
    padding: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  fieldset {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-3);
    min-width: 0;
    max-height: 9rem;
    margin: 0;
    padding: 0;
    border: none;
    overflow-y: auto;
  }
  fieldset label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
</style>
