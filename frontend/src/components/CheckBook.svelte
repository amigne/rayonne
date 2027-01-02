<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { api, type BookRecord } from '../lib/api';
  import { browse, filterParams } from '../lib/browse.svelte';
  import {
    currentValue,
    editFor,
    fieldLabel,
    reasonText,
    sameValue,
    takenFrom,
    valueText,
    type CheckedField,
    type Doubt,
    type FieldValue,
  } from '../lib/completion';
  import { keepNewIdentifiers } from '../lib/identifiers';
  import { explain, shownTitle, t } from '../lib/i18n';
  import { isPeriodical } from '../lib/issues';
  import { writes } from '../lib/moves.svelte';
  import { notices } from '../lib/notices.svelte';
  import { draft, holdDialog } from '../lib/unsaved.svelte';
  import IssueDate from './IssueDate.svelte';
  import LanguagesInput from './LanguagesInput.svelte';
  import ListInput from './ListInput.svelte';
  import SourceNames from './SourceNames.svelte';

  // The values of a book that are not sure: each one is chosen among those that were
  // found, or written, then all are confirmed at once.
  let {
    book,
    onDone,
    onOpen,
  }: {
    book: BookRecord;
    /** The book has changed. */
    onDone: () => void;
    /** Goes to another book to check. */
    onOpen: (id: string) => void;
  } = $props();

  const id = $props.id();
  let gone = false;
  $effect(() => () => {
    gone = true;
  });
  /** Fields that can be written here. The others are edited with the whole record. */
  const WRITTEN: CheckedField[] = [
    'title',
    'authors',
    'series',
    'number',
    'edition',
    'publisher',
    'pubdate',
    'languages',
    'isbn',
  ];

  interface Answer {
    doubt: Doubt;
    /** Values to choose from, that of the book first. */
    options: { value: FieldValue; sources: string[] }[];
    /** Its place in `options`, or -1 for what is written. */
    chosen: number;
    text: string;
    names: string[];
    index: number | null;
  }

  function answer(doubt: Doubt): Answer {
    const now = currentValue(book, doubt.field);
    const isNow = ({ value }: { value: FieldValue }) => sameValue(value, now);
    const known = doubt.choices.find(isNow);
    const others = doubt.choices.filter((choice) => !isNow(choice));
    const options = [{ value: now, sources: known?.sources ?? [] }, ...others];
    // Nothing else is known: it can only be refused.
    if (doubt.reason === 'ai_alone' && now) options.push({ value: null, sources: [] });
    return { doubt, options, chosen: 0, text: '', names: [], index: null };
  }
  // The panel is made again when these change.
  let answers = $state(untrack(() => book.completion.doubts.map(answer)));
  const edited = draft(() =>
    answers.map(({ chosen, text, names, index }) => [chosen, text, names, index]),
  );
  holdDialog(() => edited.changed && 'changes');
  let busy = $state(false);
  let error = $state('');
  const periodical = $derived(isPeriodical(book.type));
  /** It is not what it seemed to be: the server then completes it again. */
  const turned = $derived(answers.some((a) => a.doubt.field === 'type' && a.chosen > 0));
  let inputs: (ListInput | LanguagesInput | undefined)[] = $state([]);

  function written({ doubt, text, names, index }: Answer): FieldValue {
    if (doubt.field === 'authors' || doubt.field === 'languages') return names;
    if (doubt.field === 'series') return text.trim() ? { name: text.trim(), index } : null;
    return text.trim() || null;
  }

  /** The next book to check, among those on screen behind. */
  async function another(than: typeof book): Promise<string | undefined> {
    const shown = browse.libraries.length ? browse.libraries : [than.library_id];
    // In the others, this person could confirm nothing.
    const own = (await api.libraries()).libraries.filter(writes).map(({ id }) => id);
    const libraries = shown.filter((id) => own.includes(id));
    if (!libraries.length) return undefined;
    const { books } = await api.books(libraries, [
      ...filterParams({ ...$state.snapshot(browse.filters), to_check: true }),
      ['sort', browse.sort],
      ['order', browse.descending ? 'desc' : 'asc'],
      ['limit', '2'],
    ]);
    return books.find((other) => other.id !== than.id)?.id;
  }

  async function confirm(next: boolean): Promise<void> {
    if (busy) return;
    // The text being typed counts too.
    const given = turned ? answers.filter((a) => a.doubt.field === 'type') : answers;
    const wrong = given.some((a) => {
      const input = inputs[answers.indexOf(a)];
      return a.chosen < 0 && input && !input.commit();
    });
    if (wrong) return;
    busy = true;
    error = '';
    // Someone can open another book in the meantime.
    const checked = book;
    const name = $shownTitle(book);
    try {
      const values = given.map((a): [CheckedField, FieldValue] => [
        a.doubt.field,
        a.chosen < 0 ? written(a) : a.options[a.chosen].value,
      ]);
      const following = next ? await another(checked) : undefined;
      const changes = editFor(checked, new Map(values));
      // The first option is what the book has.
      const taken = takenFrom(
        given
          .filter((a) => a.chosen > 0)
          .map((a) => ({ field: a.doubt.field, sources: a.options[a.chosen].sources })),
      );
      if (taken.length) changes.taken = taken;
      const fields = given.map((a) => a.doubt.field);
      await keepNewIdentifiers(checked, changes);
      await api.confirmBook(checked.id, fields, changes);
      edited.saved();
      const isHere = !gone && book === checked;
      onDone();
      // The record knows then that nothing would be lost.
      await tick();
      if (following && isHere) onOpen(following);
    } catch (e) {
      error = $explain(e);
      if (gone) notices.add({ text: `${name}${$t('colon')} ${error}`, error: true });
    }
    busy = false;
  }

  const suggest = (field: string) => (text: string) =>
    api.suggestions([book.library_id], field, text).then((r) => r.values);
</script>

<form
  class="check"
  aria-labelledby="{id}-title"
  onsubmit={(e) => {
    e.preventDefault();
    void confirm(false);
  }}
>
  <h3 id="{id}-title">{$t('to_check')}</h3>
  {#each answers as answer, i (answer.doubt.field)}
    {const { field, reason } = $derived(answer.doubt)}
    <fieldset hidden={turned && field !== 'type'} disabled={turned && field !== 'type'}>
      <legend>{$fieldLabel(book, field)}</legend>
      <p class="muted">{$reasonText(book, reason)}</p>
      {#if field === 'cover'}
        <p>{$t('check_cover')}</p>
      {:else if field === 'record'}
        {#each answer.doubt.choices as { value }, n (n)}
          <button
            type="button"
            class="link"
            onclick={() => onOpen((value as { book: string }).book)}
          >
            {$valueText(field, value)}
          </button>
        {/each}
      {:else}
        {#each answer.options as { value, sources }, n (n)}
          <label>
            <input type="radio" name="{id}-{field}" value={n} bind:group={answer.chosen} />
            <span>
              {$valueText(field, value)}
              {#if sources.length}
                <small class="muted">
                  <SourceNames {sources} pages={book.completion.pages} />
                </small>
              {/if}
              {#if n === 0 && answer.options.length > 1}
                <small class="now">{$t('check_now')}</small>
              {/if}
            </span>
          </label>
        {/each}
        {#if WRITTEN.includes(field)}
          <label>
            <input type="radio" name="{id}-{field}" value={-1} bind:group={answer.chosen} />
            <span>{$t('check_other')}</span>
          </label>
          {#if answer.chosen < 0}
            {const label = $derived(
              `${$fieldLabel(book, field)}${$t('colon')} ${$t('check_other')}`,
            )}
            <div class="own">
              {#if field === 'authors'}
                <ListInput
                  bind:this={inputs[i] as ListInput}
                  {label}
                  bind:values={answer.names}
                  suggest={suggest('authors')}
                />
              {:else if field === 'languages'}
                <LanguagesInput
                  bind:this={inputs[i] as LanguagesInput}
                  library={book.library_id}
                  {label}
                  bind:values={answer.names}
                />
              {:else if field === 'pubdate' && periodical}
                <IssueDate required bind:value={answer.text} frequency={book.issue.frequency} />
              {:else if field === 'pubdate'}
                <IssueDate required ofBook bind:value={answer.text} {label} />
              {:else}
                <input aria-label={label} bind:value={answer.text} autocomplete="off" />
                {#if field === 'series' && !periodical}
                  <input
                    class="number"
                    type="number"
                    step="any"
                    aria-label={$t('series_index')}
                    bind:value={answer.index}
                  />
                {/if}
              {/if}
            </div>
          {/if}
        {/if}
      {/if}
    </fieldset>
  {/each}
  {#if turned}<p class="muted">{$t('check_type_changes')}</p>{/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <div class="actions">
    <button type="submit" class="primary" disabled={busy}>{$t('check_confirm')}</button>
    <button
      type="button"
      disabled={busy}
      onclick={(e) => {
        if (e.currentTarget.form?.reportValidity()) void confirm(true);
      }}
    >
      {$t('check_confirm_next')}
    </button>
  </div>
</form>

<style>
  .check {
    margin: var(--space-5) 0 0;
    padding: var(--space-4);
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface-2);
    font-size: var(--text-sm);
  }
  fieldset {
    min-width: 0;
    margin: 0 0 var(--space-3);
    padding: 0;
    border: none;
  }
  legend {
    padding: 0;
    font-weight: var(--weight-medium);
  }
  p {
    margin: 0 0 var(--space-1);
  }
  label {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    padding: var(--space-1) 0;
    overflow-wrap: anywhere;
  }
  label input {
    flex: none;
    width: auto;
  }
  label span {
    min-width: 0;
  }
  small {
    margin-left: var(--space-1);
    font-size: var(--text-xs);
  }
  .now {
    color: var(--accent);
  }
  .own {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    padding-left: var(--space-5);
  }
  .own > input {
    flex: 1;
    min-width: 0;
  }
  .own > .number {
    flex: 0 0 5rem;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
</style>
