<script lang="ts">
  import { tick } from 'svelte';
  import { api, type Article } from '../lib/api';
  import { explain, fill, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { draft } from '../lib/unsaved.svelte';
  import ListInput from './ListInput.svelte';
  import Modal from './Modal.svelte';

  let {
    bookId,
    articles,
    onClose,
    onSaved,
  }: {
    bookId: string;
    articles: Article[];
    onClose: () => void;
    /** The dialog may have been closed before the answer. */
    onSaved: (isHere: boolean) => void;
  } = $props();

  let lastKey = 0;
  const row = (a?: Article) => ({
    key: ++lastKey,
    title: a?.title ?? '',
    authors: [...(a?.authors ?? [])],
    section: a?.section ?? '',
    page: a?.page ?? (null as number | null),
  });

  // svelte-ignore state_referenced_locally
  const known = articles;
  // The dialog edits a copy taken when it opens.
  // svelte-ignore state_referenced_locally
  let rows = $state(articles.length ? articles.map(row) : [row()]);
  const edited = draft(() => rows);
  let inputs = $state<Record<number, ListInput | undefined>>({});
  let list = $state<HTMLOListElement>();
  const here = presence();
  let busy = $state(false);
  let error = $state('');

  const sections = $derived([...new Set(rows.map((r) => r.section.trim()).filter((s) => s))]);

  async function focus(index: number, what: string): Promise<void> {
    await tick();
    const found = list?.children[index]?.querySelectorAll<HTMLElement>(what);
    [...(found ?? [])].find((e) => !(e as HTMLButtonElement).disabled)?.focus();
  }

  function add(): void {
    rows.push(row());
    void focus(rows.length - 1, 'input');
  }

  function move(from: number, by: 1 | -1): void {
    const [moved] = rows.splice(from, 1);
    rows.splice(from + by, 0, moved);
    // The browser drops the focus of what moves. The other way remains at an end.
    const [same, other] = by < 0 ? ['.up', '.down'] : ['.down', '.up'];
    const last = by < 0 ? from + by === 0 : from + by === rows.length - 1;
    void focus(from + by, last ? other : same);
  }

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    if (busy) return;
    for (const { key } of rows) inputs[key]?.commit();
    busy = true;
    error = '';
    try {
      const written = rows.map(({ title, authors, section, page }) => ({
        title,
        authors: [...authors],
        section: section.trim() || null,
        page: page || null,
      }));
      await api.saveArticles(bookId, written, known);
      onSaved(!here.gone);
    } catch (err) {
      error = $explain(err);
      if (here.gone) tellLate($t('articles'), error);
    }
    busy = false;
  }
</script>

<Modal title={$t('articles')} {onClose} {busy} wide changed={edited.changed}>
  <form onsubmit={save}>
    <p class="hint">{$t('articles_hint')}</p>
    <ol bind:this={list}>
      {#each rows as r, i (r.key)}
        {const name = $derived($fill($t('article_n'), { n: `${i + 1}` }))}
        <li role="group" aria-label={name}>
          <div class="head">
            <span class="muted">{name}</span>
            <button
              type="button"
              class="up"
              disabled={i === 0}
              aria-label={$t('move_up')}
              title={$t('move_up')}
              onclick={() => move(i, -1)}
            >
              ↑
            </button>
            <button
              type="button"
              class="down"
              disabled={i === rows.length - 1}
              aria-label={$t('move_down')}
              title={$t('move_down')}
              onclick={() => move(i, 1)}
            >
              ↓
            </button>
            <button
              type="button"
              aria-label={$t('remove')}
              title={$t('remove')}
              onclick={() => rows.splice(i, 1)}
            >
              ✕
            </button>
          </div>
          <label class="full">
            {$t('book_title')}
            <input bind:value={r.title} required maxlength="500" autocomplete="off" />
          </label>
          <div class="full">
            <ListInput bind:this={inputs[r.key]} label={$t('authors')} bind:values={r.authors} />
          </div>
          <label>
            {$t('article_section')}
            <input
              bind:value={r.section}
              maxlength="500"
              list={`article-sections-${bookId}`}
              autocomplete="off"
            />
          </label>
          <label>
            {$t('article_page')}
            <input type="number" min="1" max="100000" step="1" bind:value={r.page} />
          </label>
        </li>
      {/each}
    </ol>
    <datalist id={`article-sections-${bookId}`}>
      {#each sections as section (section)}<option value={section}></option>{/each}
    </datalist>
    <button type="button" class="add" onclick={add}>＋ {$t('add_article')}</button>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
    </div>
  </form>
</Modal>

<style>
  .hint {
    margin: 0 0 var(--space-3);
    color: var(--muted);
    font-size: var(--text-sm);
  }
  ol {
    display: grid;
    gap: var(--space-4);
    margin: 0 0 var(--space-3);
    padding: 0;
    list-style: none;
  }
  li {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-2) var(--space-3);
    padding-bottom: var(--space-4);
    border-bottom: 1px solid var(--line-soft);
  }
  .head,
  .full {
    grid-column: 1 / -1;
  }
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-1);
    font-size: var(--text-sm);
  }
  .head span {
    flex: 1;
  }
  .head button {
    min-width: 2rem;
    padding: var(--space-1);
  }
  label {
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    gap: var(--space-1);
    min-width: 0;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-4);
  }
</style>
