<script lang="ts">
  import { api, authBlob, saveBlob } from '../lib/api';
  import type { Status } from '../lib/browse.svelte';
  import { languageName, locale, t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import EditBookDialog from './EditBookDialog.svelte';
  import Appreciation from './Appreciation.svelte';
  import PersonalExport from './PersonalExport.svelte';
  import ProposalsDialog from './ProposalsDialog.svelte';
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
  let completing = $state(false);
  let trashing = $state(false);
  let coverVersion = $state(0);

  const readable = new Set(['EPUB', 'PDF', 'CBZ', 'CBR']);

  $effect(() => {
    error = '';
    window.scrollTo(0, 0);
    api
      .book(bookId)
      .then((b) => (book = b))
      .catch((e) => (error = e instanceof Error ? e.message : 'erreur'));
  });

  async function onSaved(): Promise<void> {
    editing = false;
    completing = false;
    book = await api.book(bookId);
    coverVersion += 1;
  }

  async function setStatus(status: Status): Promise<void> {
    error = '';
    const before = book.status;
    book.status = status;
    try {
      await api.setStatus(bookId, status);
    } catch (e) {
      book.status = before;
      error = e instanceof Error ? e.message : $t('error_generic');
    }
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
      saveBlob(blob, `${book.title}.${format.toLowerCase()}`);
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
        <p><strong>{$t('library')}:</strong> {book.library}</p>
        {#if book.can_write}
          <p>
            <button class="ghost" onclick={() => (editing = true)}>✎ {$t('edit_metadata')}</button>
            {#if book.sources.length}
              <button class="ghost" onclick={() => (completing = true)}>✨ {$t('src_complete')}</button>
            {/if}
            <button class="ghost" onclick={moveToTrash} disabled={trashing}>
              🗑 {$t('move_to_trash')}
            </button>
          </p>
        {/if}

        {#if book.series}<p><strong>{$t('series')}:</strong> {book.series} #{book.series_index}</p>{/if}
        {#if book.publisher}<p><strong>{$t('publisher')}:</strong> {book.publisher}</p>{/if}
        {#if book.pubdate}<p><strong>{$t('published')}:</strong> {book.pubdate.slice(0, 10)}</p>{/if}
        {#if (book.languages ?? []).length}<p><strong>{$t('languages')}:</strong> {book.languages.map((code: string) => languageName(code, $locale)).join(', ')}</p>{/if}
        {#if (book.tags ?? []).length}<p><strong>{$t('tags')}:</strong> {book.tags.join(', ')}</p>{/if}
        {#if book.calibre_rating}
          <p><strong>{$t('calibre_rating')}:</strong> {book.calibre_rating}/5</p>
        {/if}
        {#if (book.identifiers ?? []).length}
          <p><strong>{$t('identifiers')}:</strong> {book.identifiers.map((i: any) => `${i.type}:${i.val}`).join(', ')}</p>
        {/if}

        {#each customFields(book) as f (f.label)}<p><strong>{f.name}:</strong> {f.text}</p>{/each}

        <p>
          <label>
            <strong>{$t('reading_status')}:</strong>
            <select bind:value={() => book.status, setStatus}>
              {#each ['unread', 'reading', 'read'] as status (status)}
                <option value={status}>{$t(`status_${status}`)}</option>
              {/each}
            </select>
          </label>
        </p>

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
        <PersonalExport bookId={book.id} name={book.title} />
      </div>
    </div>

    <SimilarBooks bookId={book.id} {onOpen} />
  {/if}
</section>

{#if editing}
  <EditBookDialog {book} onClose={() => (editing = false)} {onSaved} />
{/if}
{#if completing}
  <ProposalsDialog {book} onClose={() => (completing = false)} {onSaved} />
{/if}
