<script lang="ts">
  import { api, authBlob } from '../lib/api';
  import { t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import Appreciation from './Appreciation.svelte';
  import SimilarBooks from './SimilarBooks.svelte';

  let {
    bookId,
    onRead,
    onBack,
    onOpen,
  }: {
    bookId: string;
    onRead: (id: string, format: string) => void;
    onBack: () => void;
    onOpen: (id: string) => void;
  } = $props();

  let book = $state<any>(null);
  let error = $state('');

  const readable = new Set(['EPUB', 'PDF', 'CBZ']);

  $effect(() => {
    error = '';
    api
      .book(bookId)
      .then((b) => (book = b))
      .catch((e) => (error = e instanceof Error ? e.message : 'erreur'));
  });

  async function download(format: string): Promise<void> {
    try {
      const blob = await authBlob(`/books/${bookId}/formats/${format}`);
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${book.title}.${format.toLowerCase()}`;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }
</script>

<section class="detail">
  <button class="back" onclick={onBack}>← {$t('back')}</button>

  {#if error}<p class="error">{error}</p>{/if}
  {#if !book}
    <p class="muted">{$t('loading')}</p>
  {:else}
    <div class="detail__grid">
      <div class="detail__cover">
        <Cover bookId={book.id} hasCover={book.has_cover} alt={book.title} />
      </div>
      <div class="detail__info">
        <h2>{book.title}</h2>
        <p class="detail__authors">{(book.authors ?? []).join(', ')}</p>

        {#if book.series}<p><strong>{$t('series')}:</strong> {book.series} #{book.series_index}</p>{/if}
        {#if book.publisher}<p><strong>{$t('publisher')}:</strong> {book.publisher}</p>{/if}
        {#if book.pubdate}<p><strong>{$t('publisher')}:</strong> {book.pubdate.slice(0, 10)}</p>{/if}
        {#if (book.languages ?? []).length}<p><strong>{$t('languages')}:</strong> {book.languages.join(', ')}</p>{/if}
        {#if (book.tags ?? []).length}<p><strong>{$t('tags')}:</strong> {book.tags.join(', ')}</p>{/if}
        {#if (book.identifiers ?? []).length}
          <p><strong>{$t('identifiers')}:</strong> {book.identifiers.map((i: any) => `${i.type}:${i.val}`).join(', ')}</p>
        {/if}

        <div class="formats">
          <h3>{$t('formats')}</h3>
          {#each book.formats ?? [] as f (f.format)}
            <div class="format">
              <span class="format__name">{f.format}</span>
              {#if readable.has(f.format.toUpperCase())}
                <button onclick={() => onRead(book.id, f.format)}>{$t('read')}</button>
              {/if}
              {#if book.can_download}
                <button class="ghost" onclick={() => download(f.format)}>{$t('download')}</button>
              {/if}
            </div>
          {/each}
        </div>

        {#if book.comments}
          <div class="comments">
            <h3>{$t('comments')}</h3>
            <p>{book.comments}</p>
          </div>
        {/if}

        <Appreciation bookId={book.id} />
      </div>
    </div>

    <SimilarBooks bookId={book.id} {onOpen} />
  {/if}
</section>
