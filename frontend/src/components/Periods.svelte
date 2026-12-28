<script lang="ts">
  import { api } from '../lib/api';
  import { browse, filterParams } from '../lib/browse.svelte';
  import { locale, t } from '../lib/i18n';
  import { period } from '../lib/issues';

  // The years and the months of a publication, to go through its many issues.
  let { libraries }: { libraries: string[] } = $props();

  interface Count {
    value: number;
    books: number;
  }
  let months = $state.raw<{ year: number; month: number; books: number }[]>([]);

  // The period itself does not change what there is to choose from.
  const asked = $derived(
    JSON.stringify(filterParams({ ...browse.filters, published_from: '', published_to: '' })),
  );
  let last = 0;
  /** Also called when books changed. */
  export function refresh(): void {
    const number = ++last;
    api.periods(libraries, JSON.parse(asked)).then(
      (r) => {
        if (number !== last) return;
        months = r.months.map(({ month, books }) => {
          const [year, m] = month.split('-').map(Number);
          return { year, month: m, books };
        });
      },
      () => {
        if (number === last) months = [];
      },
    );
  }
  $effect(refresh);

  const years = $derived.by((): Count[] => {
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- made anew each time
    const counts = new Map<number, number>();
    for (const { year, books } of months) counts.set(year, (counts.get(year) ?? 0) + books);
    return [...counts].map(([value, books]) => ({ value, books })).reverse();
  });
  const from = $derived(browse.filters.published_from);
  const to = $derived(browse.filters.published_to);
  const isPeriod = (year: number, month?: number): boolean => {
    const wanted = period(year, month);
    return from === wanted.from && to === wanted.to;
  };
  /** The year that is chosen, or that of the month that is. */
  const year = $derived(
    years.find(
      ({ value }) =>
        isPeriod(value) ||
        Array.from({ length: 12 }, (_, i) => i + 1).some((m) => isPeriod(value, m)),
    )?.value,
  );
  const ofYear = $derived(months.filter((m) => m.year === year));

  function choose(wanted: { from: string; to: string } | null): void {
    browse.filters.published_from = wanted?.from ?? '';
    browse.filters.published_to = wanted?.to ?? '';
  }

  const number = $derived(new Intl.NumberFormat($locale));
  const monthName = $derived(new Intl.DateTimeFormat($locale, { month: 'short', timeZone: 'UTC' }));
  const longName = $derived(
    new Intl.DateTimeFormat($locale, { month: 'long', year: 'numeric', timeZone: 'UTC' }),
  );
</script>

{#snippet choice(text: string, name: string, books: number, on: boolean, run: () => void)}
  <button class={['chip', on && 'on']} aria-pressed={on} aria-label={name} onclick={run}>
    {text} <span class="count">{number.format(books)}</span>
  </button>
{/snippet}

{#if years.length > 1 || year !== undefined || ofYear.length || months.length > 1}
  <div class="periods">
    <div role="group" aria-label={$t('years')}>
      {#each years as { value, books } (value)}
        {@render choice(`${value}`, `${value}`, books, value === year, () =>
          choose(isPeriod(value) ? null : period(value)),
        )}
      {/each}
    </div>
    {#if year !== undefined}
      <div role="group" aria-label={$t('months')}>
        {#each ofYear as { month, books } (month)}
          {const day = $derived(Date.UTC(year, month - 1))}
          {const on = $derived(isPeriod(year, month))}
          {@render choice(monthName.format(day), longName.format(day), books, on, () =>
            choose(period(year, on ? undefined : month)),
          )}
        {/each}
      </div>
    {/if}
  </div>
{/if}

<style>
  .periods {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin-bottom: var(--space-4);
  }
  .periods > div {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .count {
    margin-left: var(--space-1);
    color: var(--muted);
    font-size: var(--text-xs);
  }
  .on .count {
    color: inherit;
  }
</style>
