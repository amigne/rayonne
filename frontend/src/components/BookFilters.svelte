<script lang="ts">
  import { api } from '../lib/api';
  import {
    browse,
    choosePublications,
    countFilters,
    noFilters,
    types,
    type DocumentType,
    type Filters,
    type Status,
  } from '../lib/browse.svelte';
  import { locale, t } from '../lib/i18n';
  import { languageName } from '../lib/languages';
  import { frequencies, periodicals } from '../lib/issues';
  import ListInput from './ListInput.svelte';
  import Menu from './Menu.svelte';
  import Popover from './Popover.svelte';

  // One chip by criterion: the usual ones, those that are set, and the one that
  // the user is adding.
  let {
    libraries,
    present = $bindable(),
    toCheck,
  }: {
    libraries: string[];
    /** Types of the documents of these libraries. */
    present: DocumentType[];
    /** How many of the books on screen are to check, for those who can do so. */
    toCheck: number | null;
  } = $props();

  const id = $props.id();
  const statuses: Status[] = ['unread', 'reading', 'read'];
  /** Criteria to type, with the field that their suggestions come from. */
  const names = {
    tag: 'tags',
    author: 'authors',
    series: 'series',
    publication: 'publications',
    publisher: 'publishers',
  } as const;
  type Name = keyof typeof names;
  type Criterion =
    | Name
    | 'type'
    | 'language'
    | 'rating'
    | 'status'
    | 'format'
    | 'added'
    | 'frequency'
    | 'published';

  const usual: Criterion[] = ['type', 'tag', 'language', 'rating', 'status'];
  const others: Criterion[] = [
    'author',
    'series',
    'publication',
    'frequency',
    'publisher',
    'published',
    'format',
    'added',
  ];
  const labels: Record<Criterion, string> = {
    type: 'type',
    tag: 'tags',
    language: 'column_language',
    rating: 'rating',
    status: 'reading_status',
    author: 'column_author',
    series: 'series',
    publication: 'publication',
    frequency: 'frequency',
    publisher: 'publisher',
    published: 'sort_published',
    format: 'formats',
    added: 'sort_added',
  };
  const isName = (criterion: Criterion): criterion is Name => criterion in names;

  /** The chip whose panel is open. */
  let opened = $state<Criterion | ''>('');

  const day = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium', timeZone: 'UTC' }));

  /** "Dune", "Dune +2". */
  const some = (values: string[]) =>
    values.length > 1 ? `${values[0]} +${values.length - 1}` : (values[0] ?? '');

  /** The first and last days of the criteria that have them. */
  const bounds = {
    added: ['from', 'to'],
    published: ['published_from', 'published_to'],
  } as const;

  const LAST_DAY = '9999-12-31';
  /** Browsers let people type years of six digits. */
  function setDay(bound: 'from' | 'to' | 'published_from' | 'published_to', day: string): void {
    if (day.length <= LAST_DAY.length) browse.filters[bound] = day;
  }

  /** What a criterion is set to, in short, or ''. */
  function summary(criterion: Criterion): string {
    const { filters } = browse;
    if (isName(criterion)) return some(filters[criterion]);
    switch (criterion) {
      case 'language':
        return some([...new Set(filters.language.map($languageName))]);
      case 'type':
        return allPeriodicals && filters.type.length === periodicals.length
          ? $t('types_periodical')
          : some(filters.type.map((type) => $t(`types_${type}`)));
      case 'format':
        return some(filters.format);
      case 'status':
        return some(filters.status.map((status) => $t(`status_${status}`)));
      case 'rating':
        return filters.rating && stars(filters.rating);
      case 'frequency':
        return some(filters.frequency.map((frequency) => $t(`frequency_${frequency}`)));
      case 'added':
      case 'published': {
        const dates = bounds[criterion].map((bound) => filters[bound]);
        const [from, to] = dates.map((d) => (d ? day.format(new Date(d)) : '…'));
        return dates.some(Boolean) ? `${from} – ${to}` : '';
      }
    }
  }
  const stars = (rating: string) =>
    '★'.repeat(Number(rating)) + (rating === '5' ? '' : ` ${$t('and_more')}`);

  function clear(criterion: Criterion): void {
    const none: Filters = noFilters();
    if (criterion === 'added' || criterion === 'published') {
      for (const bound of bounds[criterion]) browse.filters[bound] = '';
    } else Object.assign(browse.filters, { [criterion]: none[criterion] });
  }

  const shown = $derived([
    ...usual.filter(
      (c) =>
        summary(c) ||
        // Nothing to choose from.
        (c === 'type' ? present.length > 1 : c !== 'language' || languages.length),
    ),
    ...others.filter((c) => c === opened || summary(c)),
  ]);
  const addable = $derived(
    others.filter(
      (c) =>
        !shown.includes(c) &&
        (c !== 'format' || formats.length) &&
        (!['publication', 'frequency'].includes(c) ||
          periodicals.some((type) => present.includes(type))),
    ),
  );

  function toggled<T>(values: T[], value: T): T[] {
    return values.includes(value) ? values.filter((v) => v !== value) : [...values, value];
  }

  // The few values there are, to choose from.
  let languages = $state<string[]>([]);
  let formats = $state<string[]>([]);
  const offeredTypes = $derived(
    types.filter((type) => present.includes(type) || browse.filters.type.includes(type)),
  );
  const allPeriodicals = $derived(periodicals.every((type) => browse.filters.type.includes(type)));
  function choosePeriodicals(): void {
    const others = browse.filters.type.filter((type) => !periodicals.includes(type));
    browse.filters.type = allPeriodicals ? others : [...others, ...periodicals];
  }
  /** Codes by name of language, in the order of the names. */
  const languageCodes = $derived.by(() => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- made anew each time
    const codes = new Map<string, string[]>();
    for (const code of languages) {
      const name = $languageName(code);
      codes.set(name, [...(codes.get(name) ?? []), code]);
    }
    return new Map([...codes].sort(([a], [b]) => a.localeCompare(b, $locale)));
  });
  const chosenLanguages = $derived(
    [...languageCodes.keys()].filter((name) =>
      languageCodes.get(name)!.some((code) => browse.filters.language.includes(code)),
    ),
  );
  /** Also called when books changed: they may bring new values. */
  export function refresh(): void {
    const asked = libraries;
    for (const field of ['languages', 'formats', 'types']) {
      api.suggestions(asked, field, '').then(
        ({ values }) => {
          if (asked !== libraries) return;
          if (field === 'languages') languages = values;
          else if (field === 'formats') formats = values;
          else present = types.filter((type) => values.includes(type));
        },
        () => {},
      );
    }
  }
  $effect(refresh);
</script>

{#snippet choices<T extends string>(
  values: T[],
  name: (value: T) => string,
  chosen: T[],
  choose: (values: T[]) => void,
)}
  <div class="choices">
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
  </div>
{/snippet}

<div class="filters" role="group" aria-label={$t('filters')}>
  {#if toCheck !== null && (toCheck || browse.filters.to_check)}
    <button
      class={['chip', browse.filters.to_check && 'on']}
      aria-pressed={browse.filters.to_check}
      onclick={() => (browse.filters.to_check = !browse.filters.to_check)}
    >
      {#if browse.filters.to_check}<span aria-hidden="true">✓</span>{/if}
      {$t('to_check')} ({new Intl.NumberFormat($locale).format(toCheck)})
    </button>
  {/if}
  {#each shown as criterion (criterion)}
    <Popover
      label={$t(labels[criterion])}
      value={summary(criterion)}
      open={opened === criterion}
      onToggle={(open) => {
        // Closing a chip must not close the one that was just opened.
        if (open) opened = criterion;
        else if (opened === criterion) opened = '';
      }}
      onClear={() => clear(criterion)}
    >
      {#if isName(criterion)}
        <ListInput
          label={$t(names[criterion])}
          bind:values={
            () => browse.filters[criterion],
            (values) => {
              if (criterion === 'publication') choosePublications(values);
              else browse.filters[criterion] = values;
            }
          }
          suggest={async (text) =>
            (await api.suggestions(libraries, names[criterion], text)).values}
          known
        />
      {:else if criterion === 'type'}
        {@render choices(
          offeredTypes,
          (type) => $t(`types_${type}`),
          browse.filters.type,
          (values) => (browse.filters.type = values),
        )}
        {#if periodicals.every((type) => offeredTypes.includes(type))}
          <div class="choices both">
            <label>
              <input type="checkbox" checked={allPeriodicals} onchange={choosePeriodicals} />
              {$t('types_periodical')}
            </label>
          </div>
        {/if}
      {:else if criterion === 'frequency'}
        {@render choices(
          [...frequencies],
          (frequency) => $t(`frequency_${frequency}`),
          browse.filters.frequency,
          (values) => (browse.filters.frequency = values),
        )}
      {:else if criterion === 'status'}
        {@render choices(
          statuses,
          (status) => $t(`status_${status}`),
          browse.filters.status,
          (values) => (browse.filters.status = values),
        )}
      {:else if criterion === 'language'}
        {@render choices(
          [...languageCodes.keys()],
          (language) => language,
          chosenLanguages,
          (names) => (browse.filters.language = names.flatMap((name) => languageCodes.get(name)!)),
        )}
      {:else if criterion === 'format'}
        {@render choices(
          formats,
          (format) => format,
          browse.filters.format,
          (values) => (browse.filters.format = values),
        )}
      {:else if criterion === 'rating'}
        <div class="choices">
          {#each ['', '5', '4', '3', '2', '1'] as rating (rating)}
            <label>
              <input
                type="radio"
                name="{id}-rating"
                value={rating}
                bind:group={browse.filters.rating}
              />
              {rating ? stars(rating) : $t('any_rating')}
            </label>
          {/each}
        </div>
      {:else if criterion === 'added' || criterion === 'published'}
        {const [from, to] = $derived(bounds[criterion])}
        <div class="dates">
          <label for="{id}-{from}">{$t(`${criterion}_from`)}</label>
          <input
            id="{id}-{from}"
            type="date"
            bind:value={() => browse.filters[from], (day) => setDay(from, day)}
            max={browse.filters[to] || LAST_DAY}
          />
          <label for="{id}-{to}">{$t(`${criterion}_to`)}</label>
          <input
            id="{id}-{to}"
            type="date"
            bind:value={() => browse.filters[to], (day) => setDay(to, day)}
            min={browse.filters[from]}
            max={LAST_DAY}
          />
        </div>
      {/if}
    </Popover>
  {/each}

  {#if addable.length}
    <Menu
      label={$t('add_filter')}
      class="chip chip--add"
      start
      items={addable.map((criterion) => ({
        label: $t(labels[criterion]),
        run: () => (opened = criterion),
      }))}
    >
      {#snippet trigger()}<span aria-hidden="true">+ {$t('filter')}</span>{/snippet}
    </Menu>
  {/if}
  {#if countFilters(browse.filters)}
    <button class="ghost" onclick={() => (browse.filters = noFilters())}>
      {$t('clear_filters')}
    </button>
  {/if}
</div>

<style>
  .filters {
    /* The chips wrap along with what surrounds them. */
    display: contents;
  }
  .filters > .ghost {
    padding-block: var(--space-1);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .choices {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-height: 16rem;
    overflow-y: auto;
  }
  .choices label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .both {
    margin-top: var(--space-2);
    padding-top: var(--space-2);
    border-top: 1px solid var(--line);
  }
  .dates {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .dates label {
    color: var(--muted);
    font-size: var(--text-sm);
  }
</style>
