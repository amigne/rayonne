<script lang="ts">
  import { api, type Article, type BookContents, type BookRecord, type Chapter } from '../lib/api';
  import { t } from '../lib/i18n';
  import { bySection, isPeriodical } from '../lib/issues';
  import type { Destination } from '../lib/search';
  import ArticlesDialog from './ArticlesDialog.svelte';

  // What is inside a document: articles that people list, and chapters of its file.
  let {
    book,
    readable,
    editing = $bindable(false),
    onRead,
    onChanged,
  }: {
    book: BookRecord;
    /** Formats that the reader opens, the preferred one first. */
    readable: string[];
    editing?: boolean;
    onRead: (format: string, at: Destination) => void;
    onChanged: () => void;
  } = $props();

  let contents = $state.raw<BookContents>({ chapters: [], articles: [] });
  /** Lists that are shown whole. */
  let whole = $state({ articles: false, chapters: false });

  async function load(id: string): Promise<void> {
    // Without it, the rest of the record is still useful.
    const found = await api.contents(id).catch(() => null);
    if (found && id === book.id) contents = found;
  }
  $effect(() => {
    void load(book.id);
  });

  const table = $derived(
    readable.map((f) => contents.chapters.find((c) => c.format === f)).find((c) => c),
  );
  /** The format whose pages are those of the articles. */
  const paged = $derived(['PDF', 'CBZ', 'CBR'].find((f) => readable.includes(f)));

  const SOME = 8;
  /** One more would take the place of the button that shows it. */
  const some = <T,>(all: T[], shown: boolean): T[] =>
    shown || all.length <= SOME + 1 ? all : all.slice(0, SOME);

  const articles = $derived(some(bySection(contents.articles), whole.articles));

  const line = (a: Article): string =>
    [a.authors.join(', '), a.page && `${$t('page')} ${a.page}`].filter((part) => part).join(' · ');
</script>

{#snippet more(list: 'articles' | 'chapters', count: number)}
  {#if count > SOME + 1}
    <button class="more" aria-expanded={whole[list]} onclick={() => (whole[list] = !whole[list])}>
      {$t(whole[list] ? 'show_less' : 'show_more')}{whole[list] ? '' : ` (${count - SOME})`}
    </button>
  {/if}
{/snippet}

{#snippet entry(title: string, open: (() => void) | null)}
  {#if open}
    <button class="entry" onclick={open}>{title}</button>
  {:else}
    <span class="entry">{title}</span>
  {/if}
{/snippet}

{#if contents.articles.length || (book.can_write && isPeriodical(book.type))}
  <section>
    <h3>{$t('articles')}</h3>
    {#if contents.articles.length}
      <ol>
        {#each articles as article, i (i)}
          {const { page, section } = $derived(article)}
          <li>
            {#if section && section !== articles[i - 1]?.section}<h4>{section}</h4>{/if}
            {@render entry(
              article.title,
              paged && page ? () => onRead(paged, { location: { page } }) : null,
            )}
            {#if line(article)}<span class="about">{line(article)}</span>{/if}
          </li>
        {/each}
      </ol>
      {@render more('articles', contents.articles.length)}
    {/if}
    {#if book.can_write}
      <button onclick={() => (editing = true)}>
        {$t(contents.articles.length ? 'edit_articles' : 'add_articles')}
      </button>
    {/if}
  </section>
{/if}

{#if table}
  {const { format, entries } = $derived(table)}
  <section>
    <h3>{$t('contents')}</h3>
    <ol>
      {#each some<Chapter>(entries, whole.chapters) as { title, level, location }, i (i)}
        <li style:padding-inline-start={`${Math.min(level, 4) * 1.1}em`}>
          {@render entry(title, location && (() => onRead(format, { location })))}
        </li>
      {/each}
    </ol>
    {@render more('chapters', entries.length)}
  </section>
{/if}

{#if editing}
  <ArticlesDialog
    bookId={book.id}
    articles={contents.articles}
    onClose={() => (editing = false)}
    onSaved={() => {
      editing = false;
      onChanged();
      void load(book.id);
    }}
  />
{/if}

<style>
  section {
    margin-top: var(--space-5);
  }
  ol {
    margin: 0 0 var(--space-2);
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
  }
  li {
    padding: var(--space-1) 0;
    border-bottom: 1px solid var(--line-soft);
  }
  h4 {
    margin: var(--space-2) 0 0;
    font-size: inherit;
    font-weight: var(--weight-bold);
    overflow-wrap: anywhere;
  }
  .entry {
    display: block;
    width: 100%;
    padding: var(--space-1) 0;
    border: none;
    background: none;
    font-size: inherit;
    line-height: var(--leading-normal);
    text-align: left;
    white-space: normal;
    overflow-wrap: anywhere;
  }
  button.entry {
    color: var(--accent);
  }
  .about {
    display: block;
    color: var(--muted);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .more {
    display: block;
    margin-bottom: var(--space-2);
    padding: var(--space-1) 0;
    border: none;
    background: none;
    color: var(--accent);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .entry:is(button):hover:not(:disabled),
  .more:hover:not(:disabled) {
    background: none;
    text-decoration: underline;
  }
</style>
