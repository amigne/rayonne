<script lang="ts">
  import { api, type BookRecord } from '../lib/api';
  import {
    FIELD_LABELS,
    fieldLabel,
    licenses,
    valueText,
    type CheckedField,
    type Provenance,
  } from '../lib/completion';
  import { explain, locale, t } from '../lib/i18n';
  import { isPeriodical } from '../lib/issues';
  import { nameModules } from '../lib/modules';
  import SourceNames from './SourceNames.svelte';

  // Where the values of a book come from, and the way back.
  let { book, onUndone }: { book: BookRecord; onUndone: (id: string) => void } = $props();

  let busy = $state(false);
  let error = $state('');

  const day = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium' }));
  const known = $derived(
    (Object.keys(FIELD_LABELS) as CheckedField[]).flatMap((field) => {
      const origin = book.completion.origins[field];
      // The type of a book is that of its file.
      const isPlain = field === 'record' || (field === 'type' && !isPeriodical(book.type));
      return origin && !isPlain ? [{ field, origin }] : [];
    }),
  );

  // Their licences are only known with their names.
  $effect(() => nameModules(known.flatMap(({ origin }) => origin.sources)));

  const pages = $derived(book.completion.pages);
  /** Those whose licence asks to name them where their values are. */
  const licensed = $derived(
    Object.keys($licenses).filter((id) => known.some(({ origin }) => origin.sources.includes(id))),
  );

  function since({ origin, at, confirmed }: Provenance): string {
    const text = day.format(new Date(at));
    return confirmed && origin !== 'person' ? `${text} · ${$t('origin_confirmed')}` : text;
  }

  async function undo(): Promise<void> {
    busy = true;
    error = '';
    // Someone can open another book in the meantime.
    const { id } = book;
    try {
      await api.undoCompletion(id);
      onUndone(id);
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }
</script>

{#if known.length || book.completion.can_undo}
  <section class="origins">
    {#if licensed.length}
      <p class="muted">
        {$t('origins_licensed')}
        <SourceNames sources={licensed} {pages} />
      </p>
    {/if}
    <details>
      <summary>{$t('origins')}</summary>
      <dl>
        {#each known as { field, origin } (field)}
          <div>
            <dt>{$fieldLabel(book, field)}</dt>
            <dd>
              {#if origin.sources.length}
                <SourceNames sources={origin.sources} {pages} />,
              {:else}
                {$t(`origin_${origin.origin}`)},
              {/if}
              {since(origin)}
              {#if origin.among}
                <span class="among">
                  {$t('origin_chosen_by_ai')}
                  {#each origin.among as choice, i (i)}
                    {i ? '; ' : ''}{$valueText(field, choice.value)} –
                    <SourceNames sources={choice.sources} {pages} />
                  {/each}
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
