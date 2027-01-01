<script lang="ts">
  import { untrack } from 'svelte';
  import { locale, t } from '../lib/i18n';
  import {
    bookDates,
    dateKind,
    dateKinds,
    dateParts,
    writeDate,
    type DateKind,
    type Frequency,
  } from '../lib/issues';

  // When a document came out, with only what is known: an issue as its publication writes it, and a
  // book as a day, a month or a year, or as unknown.
  let {
    value = $bindable(),
    unknown = $bindable(false),
    frequency = null,
    ofBook = false,
    kinds: only,
    label,
    required = false,
  }: {
    value: string;
    /** Someone says that nobody knows it. */
    unknown?: boolean;
    frequency?: Frequency | null;
    ofBook?: boolean;
    /** Fewer of those of a book. */
    kinds?: DateKind[];
    /** Instead of the title above. */
    label?: string;
    required?: boolean;
  } = $props();

  const id = $props.id();
  // One that was there before the frequency changed stays, until it is replaced.
  const original = untrack(() => value);
  let parts = $state(dateParts(original));
  let picked = $state<DateKind | null>(
    original ? dateKind(original) : untrack(() => unknown) ? 'unknown' : null,
  );
  let edited = $state(false);

  const suitable = $derived(only ?? (ofBook ? bookDates : dateKinds(frequency)));
  const kinds = $derived(
    original && !edited && !suitable.includes(dateKind(original))
      ? [...suitable, dateKind(original)]
      : suitable,
  );
  const kind = $derived(picked && kinds.includes(picked) ? picked : kinds[0]);
  const months = $derived(
    Array.from({ length: 12 }, (_, i) =>
      new Intl.DateTimeFormat($locale, { month: 'long', timeZone: 'UTC' }).format(
        Date.UTC(2026, i),
      ),
    ),
  );
  /** Part of a date is no date. */
  const started = $derived(
    required ||
      // The month or the year that was known would be lost.
      (kind === 'day' && !!original && dateKind(original) !== 'day') ||
      (kind !== 'year' &&
        kind !== 'day' &&
        (parts.year !== null || parts[kind === 'week' ? 'week' : 'month'] !== null)),
  );

  function update(): void {
    edited = true;
    value = writeDate(kind, parts);
  }
  function pick(next: DateKind): void {
    // What was typed says more than what is asked for now.
    if (kind === 'day' && parts.day) {
      const { month, year } = dateParts(parts.day);
      parts = { ...parts, month, year };
    }
    picked = next;
    unknown = next === 'unknown';
    update();
  }
  $effect(() => {
    // Another frequency may ask for the date in another way.
    const now = edited ? writeDate(kind, parts) : original;
    if (now !== untrack(() => value)) value = now;
  });
</script>

<fieldset aria-label={label}>
  {#if !label}<legend>{$t('published')}</legend>{/if}
  <div>
    {#if kinds.length > 1}
      <select
        aria-label={$t('date_kind')}
        value={kind}
        onchange={(e) => pick(e.currentTarget.value as DateKind)}
      >
        {#each kinds as k (k)}<option value={k}>{$t(`date_${k}`)}</option>{/each}
      </select>
    {/if}
    {#if kind === 'day'}
      <input
        type="date"
        aria-label={$t('date_day')}
        required={started}
        disabled={!suitable.includes(kind)}
        bind:value={parts.day}
        oninput={update}
      />
    {:else if kind !== 'unknown'}
      {#if kind === 'week'}
        <input
          class="short"
          type="number"
          min="1"
          max="53"
          aria-label={$t('week')}
          placeholder={$t('week')}
          required={started}
          disabled={!suitable.includes(kind)}
          bind:value={parts.week}
          oninput={update}
        />
      {:else if kind === 'month'}
        <select
          aria-label={$t('month')}
          required={started}
          disabled={!suitable.includes(kind)}
          bind:value={parts.month}
          onchange={update}
        >
          <option value={null}>{$t('month')}</option>
          {#each months as name, i (i)}<option value={i + 1}>{name}</option>{/each}
        </select>
      {/if}
      <input
        class="short"
        id="{id}-year"
        type="number"
        min="1"
        max="9998"
        aria-label={$t('year')}
        placeholder={$t('year')}
        required={started}
        disabled={!suitable.includes(kind)}
        bind:value={parts.year}
        oninput={update}
      />
    {/if}
  </div>
</fieldset>

<style>
  fieldset {
    min-width: 0;
    margin: 0;
    padding: 0;
    border: none;
  }
  legend {
    padding: 0 0 var(--space-1);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  div {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  select,
  input {
    flex: 1 1 7rem;
    min-width: 0;
    font-size: var(--text-base);
  }
  .short {
    flex: 1 1 5rem;
  }
</style>
