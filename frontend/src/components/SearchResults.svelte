<script lang="ts">
  import { cardTitle, issueLine, t } from '../lib/i18n';
  import type { Destination, SearchResult } from '../lib/search';
  import Cover from './Cover.svelte';
  import TypeBadge from './TypeBadge.svelte';

  let {
    results,
    origins,
    onOpen,
    onRead,
  }: {
    results: SearchResult[];
    /** Names of the libraries, if they matter. */
    origins: Map<string, string> | null;
    onOpen: (bookId: string) => void;
    onRead: (bookId: string, format: string, at: Destination) => void;
  } = $props();
</script>

<ul>
  {#each results as book (book.id)}
    <li>
      <button class="cover" tabindex="-1" aria-hidden="true" onclick={() => onOpen(book.id)}>
        <Cover bookId={book.id} hasCover={book.has_cover} alt="" title={$cardTitle(book)} />
      </button>
      <div class="book">
        <button class="title" onclick={() => onOpen(book.id)}>{$cardTitle(book)}</button>
        <span class="muted">
          {$issueLine(book)}
          <TypeBadge type={book.type} />
          {#if origins}<span class="origin">{origins.get(book.library_id)}</span>{/if}
        </span>
        {#each book.articles as article, i (i)}
          {const { page, format } = $derived(article)}
          <button
            class="passage"
            title={page && format ? $t('open_article') : undefined}
            onclick={() =>
              page && format ? onRead(book.id, format, { location: { page } }) : onOpen(book.id)}
          >
            <span class="muted">{$t('article')}{$t('colon')}</span>
            {article.title}
            {#if article.authors.length}
              <span class="muted">· {article.authors.join(', ')}</span>
            {/if}
            {#if page}<span class="muted">· {$t('page')} {page}</span>{/if}
          </button>
        {/each}
        {#each book.passages as passage, i (i)}
          <button
            class="passage"
            title={$t('open_passage')}
            onclick={() => onRead(book.id, passage.format, passage)}
          >
            {#if passage.location.page}
              <span class="muted">{$t('page')} {passage.location.page} · </span>
            {/if}
            {passage.cut_start
              ? '…'
              : ''}{#each passage.text as piece, j (j)}{#if piece.found}<mark>
                  {piece.text}
                </mark>{:else}{piece.text}{/if}{/each}{passage.cut_end ? '…' : ''}
          </button>
        {/each}
      </div>
    </li>
  {/each}
</ul>

<style>
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: flex-start;
    gap: var(--space-4);
    padding: var(--space-4) 0;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  button {
    border: none;
    background: none;
    text-align: left;
  }
  .cover {
    flex: 0 0 4.5rem;
    padding: 0;
  }
  .book {
    display: flex;
    flex: 1;
    flex-direction: column;
    align-items: flex-start;
    min-width: 0;
  }
  .title {
    padding: 0;
    font-weight: var(--weight-medium);
    overflow-wrap: anywhere;
  }
  .title:hover {
    text-decoration: underline;
  }
  .passage {
    display: block;
    width: 100%;
    margin-top: var(--space-2);
    padding: var(--space-2) var(--space-3);
    border-left: 3px solid var(--line);
    border-radius: 0;
    font-size: var(--text-sm);
    line-height: var(--leading-normal);
    white-space: normal;
    overflow-wrap: anywhere;
  }
  .passage:hover {
    border-color: var(--accent);
  }
  mark {
    background: color-mix(in srgb, var(--highlight) 40%, transparent);
    color: inherit;
    font-weight: var(--weight-medium);
  }
</style>
