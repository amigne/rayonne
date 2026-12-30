<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type NameField, type SameNames } from '../lib/api';
  import { countBooks, explain, fill, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import ListInput from './ListInput.svelte';
  import Modal from './Modal.svelte';

  // Finds the same name written in several ways, and keeps one.
  let {
    libraryId,
    onChanged,
    onClose,
  }: { libraryId: string; onChanged: () => void; onClose: () => void } = $props();

  type Group = { names: SameNames; merged: string[]; into: string };

  const FIELDS: NameField[] = ['authors', 'series', 'publishers', 'tags'];
  let field = $state<NameField>('authors');
  let totals = $state<Record<NameField, number> | null>(null);
  let groups = $state<Record<NameField, Group[]>>({
    authors: [],
    series: [],
    publishers: [],
    tags: [],
  });
  let busy = $state(false);
  let error = $state('');
  const here = presence();
  let result = $state('');

  // Any names, chosen by hand.
  let others = $state<string[]>([]);
  let into = $state('');
  let input = $state<ListInput>();

  async function load(): Promise<void> {
    try {
      const found = await api.duplicates(libraryId);
      for (const f of FIELDS) groups[f] = found[f].groups.map((names) => prepare(f, names));
      totals = Object.fromEntries(FIELDS.map((f) => [f, found[f].total])) as typeof totals;
    } catch (e) {
      error = $explain(e);
    }
  }
  onMount(async () => {
    await load();
    field = FIELDS.find((f) => groups[f].length) ?? field;
  });

  function prepare(f: NameField, names: SameNames): Group {
    // The most used one, but "First Last" rather than "Last, First".
    const plain = f === 'authors' ? names.find((n) => !n.name.includes(',')) : undefined;
    const merged = names.map((n) => n.name);
    // What was chosen stays when another group changes.
    const former = groups[f].find(
      (g) => g.names.map((n) => n.name).join('\n') === merged.join('\n'),
    );
    return former ? { ...former, names } : { names, merged, into: (plain ?? names[0]).name };
  }

  async function act(action: () => Promise<string>): Promise<boolean> {
    busy = true;
    error = result = '';
    let done = false;
    try {
      result = await action();
      await load();
      done = true;
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t('names_title'), error);
    }
    busy = false;
    return done;
  }

  function merge(names: string[], name: string): Promise<boolean> {
    return act(async () => {
      const { books, unknown } = await api.mergeNames(libraryId, field, names, name.trim());
      onChanged();
      const merged = `${name.trim()}${$t('names_merged')} ${$countBooks(books)}.`;
      if (!unknown.length) return merged;
      return `${merged} ${$fill($t('names_not_here'), { names: unknown.join(' ; ') })}`;
    });
  }

  function distinct(group: Group): void {
    void act(async () => {
      await api.distinctNames(
        libraryId,
        field,
        group.names.map((n) => n.name),
      );
      return '';
    });
  }

  async function mergeOthers(e: Event): Promise<void> {
    e.preventDefault();
    if (input && !input.commit()) return;
    if (!others.length || !into.trim()) return;
    if (await merge($state.snapshot(others), into)) {
      others = [];
      into = '';
    }
  }

  function show(f: NameField): void {
    field = f;
    others = [];
    into = '';
  }

  /** Something would change: at least one name is not already the one to keep. */
  const useful = (g: Group) => !!g.into.trim() && g.merged.some((name) => name !== g.into.trim());
</script>

<Modal title={$t('names_title')} {onClose} {busy} wide changed={others.length > 0 || !!into.trim()}>
  <p class="muted">{$t('names_hint')}</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <p class="result" role="status">{result}</p>
  {#if totals}
    <div class="modes">
      {#each FIELDS as f (f)}
        <button
          class={f === field ? 'active' : ''}
          aria-pressed={f === field}
          onclick={() => show(f)}
        >
          {$t(f === 'series' ? 'names_series' : f)} ({totals[f]})
        </button>
      {/each}
    </div>

    {#each groups[field] as group (group.names.map((n) => n.name).join('\n'))}
      <fieldset disabled={busy}>
        <legend>{group.names[0].name}</legend>
        {#each group.names as n (n.name)}
          <label class="name">
            <input type="checkbox" bind:group={group.merged} value={n.name} />
            <span>{n.name}</span>
            <span class="muted">{$countBooks(n.books)}</span>
          </label>
        {/each}
        <div class="keep">
          <label>
            {$t('names_keep')}
            <select
              value={group.names.some((n) => n.name === group.into) ? group.into : ''}
              onchange={(e) => (group.into = e.currentTarget.value)}
            >
              {#each group.names as n (n.name)}<option>{n.name}</option>{/each}
              <option value="">{$t('names_other')}</option>
            </select>
          </label>
          {#if !group.names.some((n) => n.name === group.into)}
            <input bind:value={group.into} aria-label={$t('names_keep')} />
          {/if}
          <button class="ghost" onclick={() => distinct(group)}>{$t('names_distinct')}</button>
          <button disabled={!useful(group)} onclick={() => merge(group.merged, group.into)}>
            {$t('names_merge')}
          </button>
        </div>
      </fieldset>
    {:else}
      <p>{$t('names_none')}</p>
    {/each}
    {#if totals[field] > groups[field].length}<p class="muted">{$t('names_more')}</p>{/if}

    {#key field}
      <form onsubmit={mergeOthers}>
        <h3>{$t('names_by_hand')}</h3>
        <ListInput
          bind:this={input}
          label={$t('names_replace')}
          bind:values={others}
          suggest={(text) => api.suggestions([libraryId], field, text).then((r) => r.values)}
          known
          refusal={$t('names_unknown')}
        />
        <label class="into">
          {$t('names_with')}
          <input bind:value={into} disabled={busy} />
        </label>
        <button type="submit" disabled={busy || !into.trim()}>{$t('names_merge')}</button>
      </form>
    {/key}
  {:else if !error}
    <p class="muted">{$t('loading')}</p>
  {/if}
</Modal>

<style>
  p {
    margin: 0 0 var(--space-3);
  }
  .result:empty {
    display: none;
  }
  .modes {
    flex-wrap: wrap;
    margin-bottom: var(--space-4);
  }
  fieldset {
    min-width: 0;
    margin: 0 0 var(--space-4);
    padding: var(--space-2) var(--space-3) var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
  }
  legend {
    max-width: 100%;
    padding: 0 var(--space-1);
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
  }
  .name {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    overflow-wrap: anywhere;
  }
  .name .muted {
    margin-left: auto;
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  .keep {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  .keep label,
  .into {
    display: flex;
    flex: 1 1 12rem;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  select,
  input:not([type='checkbox']) {
    min-width: 0;
    max-width: 100%;
    font-size: var(--text-base);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  form button {
    align-self: end;
  }
  .into {
    flex: none;
  }
  h3 {
    margin: 0;
    font-size: var(--text-base);
  }
</style>
