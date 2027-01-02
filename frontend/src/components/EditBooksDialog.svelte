<script lang="ts">
  import { api, type CustomColumn, type SharedValues } from '../lib/api';
  import { types } from '../lib/browse.svelte';
  import { editTogether } from '../lib/edits.svelte';
  import { countBooks, explain, fill, issueDate, t } from '../lib/i18n';
  import { languageName } from '../lib/languages';
  import { presence, tellLate } from '../lib/late';
  import { roles } from '../lib/people';
  import { changeOf, entry, isComplete, type Entry, type Mode } from '../lib/together';
  import { draft } from '../lib/unsaved.svelte';
  import IssueDate from './IssueDate.svelte';
  import LanguagesInput from './LanguagesInput.svelte';
  import ListInput from './ListInput.svelte';
  import Modal from './Modal.svelte';

  // Gives the same values to many books. Each property says what becomes of it, so that a
  // field that stays empty never erases anything.
  let {
    libraryId,
    chosen,
    inOrder,
    onClose,
    onStarted,
  }: {
    libraryId: string;
    chosen: string[];
    /** The same books, in the order in which they are shown. */
    inOrder: () => Promise<string[]>;
    onClose: () => void;
    onStarted: () => void;
  } = $props();

  // Those chosen when it opens.
  // svelte-ignore state_referenced_locally
  const books = chosen;
  const here = presence();
  let shared = $state.raw<SharedValues | null>(null);
  let entries = $state<Record<string, Entry>>({});
  let numbers = $state(false);
  let from = $state<number | null>(1);
  /** The summary is on screen, to be accepted. */
  let checking = $state(false);
  let busy = $state(false);
  let error = $state('');
  const edited = draft(() => [entries, numbers]);

  const LISTS = ['authors', ...roles, 'tags', 'languages'];
  $effect(() => {
    api.sharedValues(libraryId, books).then(
      (found) => {
        const names = ['type', ...LISTS, 'series', 'publisher', 'pubdate'];
        for (const c of found.columns) names.push(`#${c.label}`);
        entries = Object.fromEntries(names.map((name) => [name, entry()]));
        edited.saved();
        shared = found;
      },
      (e) => (error = $explain(e)),
    );
  });

  // Calibre computes some columns, and long texts belong to one book.
  const columns = $derived(
    (shared?.columns ?? []).filter((c) => !['composite', 'comments'].includes(c.datatype)),
  );
  const type = $derived(entries.type?.value || shared?.values.type?.value || '');
  const isOfComics = $derived(
    type === 'comic' || roles.some((role) => shared?.names[role]?.length),
  );

  const nameOf = (name: string): string => {
    if (name.startsWith('#')) return columns.find((c) => `#${c.label}` === name)?.name ?? name;
    if (roles.some((role) => role === name)) return $t(`role_${name}`);
    return $t(name === 'pubdate' ? 'published' : name);
  };
  const shown = (name: string, value: string): string => {
    if (name === 'languages') return $languageName(value);
    if (name === 'pubdate') return $issueDate(value);
    if (name === 'type') return $t(`type_${value}`);
    const column = columns.find((c) => `#${c.label}` === name);
    if (column?.datatype === 'bool') return $t(value === '1' ? 'yes' : 'no');
    if (column?.datatype === 'rating') return `${Number(value) / 2}/5`;
    return column?.datatype === 'datetime' ? value.slice(0, 10) : value;
  };

  /** What the books have now, if it is the same for all of them. */
  function now(name: string, isList: boolean): string {
    if (!shared) return '';
    if (isList) {
      const names = shared.names[name] ?? [];
      const all = names.filter((one) => one.books === shared!.total);
      const text = all.map((one) => shown(name, one.name)).join(', ');
      if (all.length < names.length) return [text, $t('edit_several')].filter(Boolean).join(' + ');
      return text || $t('edit_none');
    }
    const value = shared.values[name];
    if (value?.several) return $t('edit_several');
    return value?.value ? shown(name, value.value) : $t('edit_none');
  }

  const inputs: Record<string, ListInput | LanguagesInput | undefined> = $state({});
  const suggest = (field: string) => (text: string) =>
    api.suggestions([libraryId], field, text).then((r) => r.values);
  let options = $state<Record<string, string[]>>({});
  let timer: ReturnType<typeof setTimeout> | undefined;
  function suggestInto(field: string, text: string): void {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      if (text.trim()) options[field] = await suggest(field)(text.trim()).catch(() => []);
    }, 200);
  }

  const changing = $derived(Object.entries(entries).filter(([, one]) => one.mode !== 'keep'));
  const summary = $derived.by(() => {
    const names = (name: string, all: string[]) => all.map((one) => shown(name, one)).join(', ');
    const lines = changing.map(([name, one]) => {
      const { mode, value, add, remove, replace } = one;
      const what =
        mode === 'empty'
          ? $t(name === 'pubdate' ? 'date_unknown' : 'edit_sum_empty')
          : mode === 'set'
            ? shown(name, value)
            : mode === 'replace'
              ? $fill($t('edit_sum_replace'), { names: names(name, replace) })
              : [
                  add.length && $fill($t('edit_sum_add'), { names: names(name, add) }),
                  remove.length && $fill($t('edit_sum_remove'), { names: names(name, remove) }),
                ]
                  .filter(Boolean)
                  .join($t('edit_sum_and'));
      return { name: nameOf(name), what };
    });
    if (numbers) {
      lines.push({
        name: $t('series_index'),
        what: $fill($t('edit_sum_numbers'), { from: from! }),
      });
    }
    return lines;
  });

  function review(e: Event): void {
    e.preventDefault();
    error = '';
    // The texts still being typed count.
    for (const input of Object.values(inputs)) if (input?.commit() === false) return;
    const missing = changing.find(([, one]) => !isComplete(one));
    if (missing || (numbers && from === null)) {
      const field = missing ? nameOf(missing[0]) : $t('series_index');
      error = `${field}${$t('colon')} ${$t('rejected_value_needed')}`;
    } else if (!summary.length) error = $t('rejected_nothing_to_change');
    else checking = true;
  }

  async function save(): Promise<void> {
    busy = true;
    error = '';
    try {
      const change = changeOf($state.snapshot(entries), numbers ? from : null);
      await editTogether(libraryId, numbers ? await inOrder() : books, change);
      if (!here.gone) onStarted();
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t('edit_metadata'), error);
      busy = false;
    }
  }
  const focus = (node: HTMLElement) => node.focus();
</script>

{#snippet mode(name: string, modes: Mode[])}
  <select bind:value={entries[name].mode} aria-label={nameOf(name)} aria-describedby="now-{name}">
    {#each modes as mode (mode)}<option value={mode}>
        {$t(name === 'pubdate' && mode === 'empty' ? 'date_unknown' : `edit_mode_${mode}`)}
      </option>{/each}
  </select>
{/snippet}

{#snippet row(name: string, isList: boolean, modes: Mode[])}
  <div class="what">
    <strong>{nameOf(name)}</strong>
    <span class="muted" id="now-{name}">{now(name, isList)}</span>
  </div>
  {@render mode(name, modes)}
{/snippet}

{#snippet names(name: string, key: 'add' | 'replace', label: string)}
  {#if name === 'languages'}
    <LanguagesInput
      bind:this={inputs[name]}
      library={libraryId}
      {label}
      bind:values={entries[name][key]}
    />
  {:else}
    <ListInput
      bind:this={inputs[name]}
      {label}
      bind:values={entries[name][key]}
      suggest={name.startsWith('#') ? undefined : suggest(name === 'tags' ? 'tags' : 'authors')}
    />
  {/if}
{/snippet}

{#snippet list(name: string)}
  <div class="property">
    {@render row(name, true, ['keep', 'change', 'replace', 'empty'])}
    {#if entries[name].mode === 'change'}
      <div class="values">
        {@render names(name, 'add', $t('edit_add'))}
        {#if shared?.names[name]?.length}
          <fieldset>
            <legend>{$t('edit_remove')}</legend>
            {#each shared.names[name] as one (one.name)}
              <label class="check">
                <input type="checkbox" value={one.name} bind:group={entries[name].remove} />
                {shown(name, one.name)} <span class="muted">({one.books})</span>
              </label>
            {/each}
          </fieldset>
        {/if}
      </div>
    {:else if entries[name].mode === 'replace'}
      <div class="values">{@render names(name, 'replace', $t('edit_new'))}</div>
    {/if}
  </div>
{/snippet}

{#snippet text(name: string, field: string)}
  <div class="property">
    {@render row(name, false, ['keep', 'set', 'empty'])}
    {#if entries[name].mode === 'set'}
      <div class="values">
        <input
          bind:value={entries[name].value}
          list="together-{name}"
          aria-label={$fill($t('edit_new_of'), { name: nameOf(name) })}
          oninput={() => suggestInto(field, entries[name].value)}
          autocomplete="off"
          required
        />
        <datalist id="together-{name}">
          {#each options[field] ?? [] as option (option)}<option value={option}></option>{/each}
        </datalist>
      </div>
    {/if}
  </div>
{/snippet}

{#snippet column(c: CustomColumn)}
  {const name = $derived(`#${c.label}`)}
  {const label = $derived($fill($t('edit_new_of'), { name: c.name }))}
  <div class="property">
    {@render row(name, false, ['keep', 'set', 'empty'])}
    {#if entries[name].mode === 'set'}
      <div class="values">
        {#if c.datatype === 'bool' || (c.datatype === 'enumeration' && c.choices)}
          <select bind:value={entries[name].value} aria-label={label} required>
            {#if c.datatype === 'bool'}
              <option value="1">{$t('yes')}</option>
              <option value="0">{$t('no')}</option>
            {:else}
              {#each new Set(c.choices) as choice (choice)}
                <option value={choice}>{choice}</option>
              {/each}
            {/if}
          </select>
        {:else if c.datatype === 'rating'}
          <input
            type="number"
            min="0"
            max="5"
            step="0.5"
            aria-label={label}
            required
            bind:value={
              () => (entries[name].value === '' ? null : Number(entries[name].value) / 2),
              (v) => (entries[name].value = v === null ? '' : `${Math.round(v * 2)}`)
            }
          />
        {:else}
          <input
            type={c.datatype === 'datetime'
              ? 'date'
              : ['int', 'float'].includes(c.datatype)
                ? 'number'
                : 'text'}
            step={c.datatype === 'float' ? 'any' : undefined}
            value={entries[name].value}
            oninput={(e) => (entries[name].value = e.currentTarget.value)}
            aria-label={label}
            required
          />
        {/if}
      </div>
    {/if}
  </div>
{/snippet}

<Modal title={$t('edit_metadata')} {onClose} {busy} wide changed={edited.changed}>
  {#if !shared}
    {#if error}<p class="error" role="alert">{error}</p>{:else}<p>{$t('loading')}</p>{/if}
  {:else if checking}
    <p tabindex="-1" {@attach focus}>
      {$fill($t('edit_summary'), { books: $countBooks(shared.total) })}
    </p>
    <dl>
      {#each summary as { name, what }, i (i)}<dt>{name}</dt>
        <dd>{what}</dd>{/each}
    </dl>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button class="ghost" disabled={busy} onclick={() => (checking = false)}>{$t('back')}</button>
      <button class="primary" disabled={busy} onclick={save}>
        {$fill($t('edit_apply'), { books: $countBooks(shared.total) })}
      </button>
    </div>
  {:else}
    <form onsubmit={review}>
      <p>{$fill($t('edit_intro'), { books: $countBooks(shared.total) })}</p>
      <div class="property">
        {@render row('type', false, ['keep', 'set'])}
        {#if entries.type.mode === 'set'}
          <div class="values">
            <select
              bind:value={entries.type.value}
              aria-label={$fill($t('edit_new_of'), { name: $t('type') })}
              required
            >
              {#each types as type (type)}<option value={type}>{$t(`type_${type}`)}</option>{/each}
            </select>
          </div>
        {/if}
      </div>
      {@render list('authors')}
      {#if isOfComics}{#each roles as role (role)}{@render list(role)}{/each}{/if}
      {@render text('series', 'series')}
      <div class="property">
        <label class="check">
          <input type="checkbox" bind:checked={numbers} />
          {$t('edit_numbers')}
        </label>
        {#if numbers}
          <input
            type="number"
            step="any"
            bind:value={from}
            aria-label={$t('edit_numbers_from')}
            aria-describedby="together-numbers"
            required
          />
          <p class="muted values" id="together-numbers">{$t('edit_numbers_hint')}</p>
        {/if}
      </div>
      {@render text('publisher', 'publishers')}
      <div class="property">
        {@render row('pubdate', false, ['keep', 'set', 'empty'])}
        {#if entries.pubdate.mode === 'set'}
          <div class="values">
            <IssueDate
              ofBook
              kinds={['day', 'month', 'year']}
              bind:value={entries.pubdate.value}
              label={$fill($t('edit_new_of'), { name: $t('published') })}
              required
            />
          </div>
        {/if}
      </div>
      {@render list('tags')}
      {@render list('languages')}
      {#each columns as c (c.label)}
        {#if c.is_multiple}{@render list(`#${c.label}`)}{:else}{@render column(c)}{/if}
      {/each}
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button type="button" class="ghost" onclick={onClose}>{$t('cancel')}</button>
        <button type="submit" class="primary">{$t('edit_review')}</button>
      </div>
    </form>
  {/if}
</Modal>

<style>
  p {
    margin: 0;
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  /* Native controls, such as the date picker, follow the theme. */
  :global(:root[data-theme='dark']) form {
    color-scheme: dark;
  }
  .property {
    display: grid;
    grid-template-columns: 1fr minmax(11rem, auto);
    align-items: center;
    gap: var(--space-2) var(--space-3);
    padding-bottom: var(--space-3);
    border-bottom: 1px solid var(--line);
  }
  .what {
    display: flex;
    flex-direction: column;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .muted {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .values {
    display: flex;
    flex-direction: column;
    grid-column: 1 / -1;
    gap: var(--space-2);
    min-width: 0;
  }
  .values input:not([type='checkbox']),
  .values select {
    width: 100%;
    box-sizing: border-box;
  }
  fieldset {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-3);
    max-height: 10rem;
    margin: 0;
    padding: 0;
    border: none;
    overflow-y: auto;
  }
  legend {
    padding: 0;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .check {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    overflow-wrap: anywhere;
  }
  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--space-2) var(--space-4);
    margin: var(--space-4) 0;
  }
  dt {
    font-weight: var(--weight-medium);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  @media (max-width: 34rem) {
    .property {
      grid-template-columns: 1fr;
    }
  }
</style>
