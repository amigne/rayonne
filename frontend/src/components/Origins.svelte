<script lang="ts">
  import { api, type BookRecord } from '../lib/api';
  import {
    FIELD_LABELS,
    sourceNames,
    valueText,
    type CheckedField,
    type Provenance,
  } from '../lib/completion';
  import { explain, locale, t } from '../lib/i18n';

  // Where the values of a book come from, and the way back.
  let { book, onUndone }: { book: BookRecord; onUndone: () => void } = $props();

  let busy = $state(false);
  let error = $state('');

  const day = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium' }));
  const known = $derived(
    (Object.keys(FIELD_LABELS) as CheckedField[]).flatMap((field) => {
      const origin = book.completion.origins[field];
      return origin && field !== 'record' ? [{ field, origin }] : [];
    }),
  );

  function describe({ origin, sources, at, confirmed }: Provenance): string {
    const from = sources.length ? $sourceNames(sources) : $t(`origin_${origin}`);
    const text = `${from}, ${day.format(new Date(at))}`;
    return confirmed && origin !== 'person' ? `${text} · ${$t('origin_confirmed')}` : text;
  }

  async function undo(): Promise<void> {
    busy = true;
    error = '';
    try {
      await api.undoCompletion(book.id);
      onUndone();
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }
</script>

{#if known.length || book.completion.can_undo}
  <section class="origins">
    <details>
      <summary>{$t('origins')}</summary>
      <dl>
        {#each known as { field, origin } (field)}
          <div>
            <dt>{$t(FIELD_LABELS[field])}</dt>
            <dd>
              {describe(origin)}
              {#if origin.among}
                <span class="among">
                  {$t('origin_chosen_by_ai')}
                  {origin.among
                    .map((c) => `${$valueText(field, c.value)} (${$sourceNames(c.sources)})`)
                    .join(' ; ')}
                </span>
              {/if}
            </dd>
          </div>
        {/each}
      </dl>
      {#if book.can_write && book.completion.can_undo}
        <p class="muted">{$t('completion_undo_hint')}</p>
        <button disabled={busy} onclick={undo}>{$t('completion_undo')}</button>
      {/if}
      {#if error}<p class="error" role="alert">{error}</p>{/if}
    </details>
  </section>
{/if}

<style>
  section {
    margin-top: var(--space-5);
    font-size: var(--text-sm);
  }
  summary {
    color: var(--accent);
    font-weight: var(--weight-medium);
    cursor: pointer;
  }
  dl {
    margin: var(--space-2) 0;
  }
  dl > div {
    display: flex;
    justify-content: space-between;
    gap: var(--space-4);
    padding: var(--space-1) 0;
    border-bottom: 1px solid var(--line-soft);
  }
  dt {
    color: var(--muted);
  }
  .among {
    display: block;
    color: var(--muted);
    font-size: var(--text-xs);
  }
  dd {
    min-width: 0;
    margin: 0;
    text-align: right;
    overflow-wrap: anywhere;
  }
</style>
