<script lang="ts">
  import { api, authBlob } from '../lib/api';
  import { t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import EditBookDialog from './EditBookDialog.svelte';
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
  let editing = $state(false);
  let trashing = $state(false);
  let coverVersion = $state(0);

  const readable = new Set(['EPUB', 'PDF', 'CBZ', 'CBR']);

  $effect(() => {
    error = '';
    api
      .book(bookId)
      .then((b) => (book = b))
      .catch((e) => (error = e instanceof Error ? e.message : 'erreur'));
  });

  async function onSaved(): Promise<void> {
    editing = false;
    book = await api.book(bookId);
    coverVersion += 1;
  }

  async function moveToTrash(): Promise<void> {
    trashing = true;
    try {
      await api.trashBook(bookId);
      onBack();
    } catch (e) {
      error = e instanceof Error ? e.message : $t('error_generic');
      trashing = false;
    }
  }

  /** Custom columns that have a value, ready to display. */
  function customFields(b: any): { label: string; name: string; text: string }[] {
    return (b.custom_columns ?? [])
      .map((c: any) => {
        const values = b.custom
          .filter((v: any) => v.label === c.label)
          .map(({ value }: { value: string }) => {
            if (c.datatype === 'bool') return value === '1' ? $t('yes') : $t('no');
            if (c.datatype === 'rating') return `${Number(value) / 2}/5`;
            if (c.datatype === 'datetime') return value.slice(0, 10);
            return value;
          });
        return { label: c.label, name: c.name, text: values.join(', ') };
      })
      .filter((f: { text: string }) => f.text);
  }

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
        {#key coverVersion}
          <Cover bookId={book.id} hasCover={book.has_cover} alt={book.title} />
        {/key}
      </div>
      <div class="detail__info">
        <h2>{book.title}</h2>
        <p class="detail__authors">{(book.authors ?? []).join(', ')}</p>
        {#if book.can_write}
          <p>
            <button class="ghost" onclick={() => (editing = true)}>✎ {$t('edit_metadata')}</button>
            <button class="ghost" onclick={moveToTrash} disabled={trashing}>
              🗑 {$t('move_to_trash')}
            </button>
          </p>
        {/if}

        {#if book.series}<p><strong>{$t('series')}:</strong> {book.series} #{book.series_index}</p>{/if}
        {#if book.publisher}<p><strong>{$t('publisher')}:</strong> {book.publisher}</p>{/if}
        {#if book.pubdate}<p><strong>{$t('published')}:</strong> {book.pubdate.slice(0, 10)}</p>{/if}
        {#if (book.languages ?? []).length}<p><strong>{$t('languages')}:</strong> {book.languages.join(', ')}</p>{/if}
        {#if (book.tags ?? []).length}<p><strong>{$t('tags')}:</strong> {book.tags.join(', ')}</p>{/if}
        {#if (book.identifiers ?? []).length}
          <p><strong>{$t('identifiers')}:</strong> {book.identifiers.map((i: any) => `${i.type}:${i.val}`).join(', ')}</p>
        {/if}

        {#each customFields(book) as f (f.label)}<p><strong>{f.name}:</strong> {f.text}</p>{/each}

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

        <Appreciation bookId={book.id} formats={(book.formats ?? []).map((f: any) => f.format)} />
      </div>
    </div>

    <SimilarBooks bookId={book.id} {onOpen} />
  {/if}
</section>

{#if editing}
  <EditBookDialog {book} onClose={() => (editing = false)} {onSaved} />
{/if}
