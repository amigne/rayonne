<script lang="ts">
  import { untrack } from 'svelte';
  import { fly, fade } from 'svelte/transition';
  import { api, authBlob, saveBlob, type BookRecord } from '../lib/api';
  import { coverReplaced } from '../lib/books.svelte';
  import { dialogs } from '../lib/dialogs.svelte';
  import { draggedFormat, dropped, hasFiles } from '../lib/drop';
  import { readerOf } from '../lib/formats';
  import { isComic, type Status } from '../lib/browse.svelte';
  import { holdPage, keepFocus } from '../lib/focus';
  import {
    byline,
    cardTitle,
    explain,
    fileSize,
    fill,
    inSeries,
    issueDate,
    shownTitle,
    t,
    tFor,
  } from '../lib/i18n';
  import { languageName } from '../lib/languages';
  import { isPeriodical } from '../lib/issues';
  import { moves } from '../lib/moves.svelte';
  import { notices } from '../lib/notices.svelte';
  import { roles, withoutRole } from '../lib/people';
  import type { Destination } from '../lib/search';
  import { holdView, losses, unsaved } from '../lib/unsaved.svelte';
  import { currentValue } from '../lib/completion';
  import { paragraphs } from '../lib/text';
  import AddFormats from './AddFormats.svelte';
  import CleaningDialog from './CleaningDialog.svelte';
  import CheckBook from './CheckBook.svelte';
  import ChipSelect from './ChipSelect.svelte';
  import Contents from './Contents.svelte';
  import Cover from './Cover.svelte';
  import Menu from './Menu.svelte';
  import EditBookDialog from './EditBookDialog.svelte';
  import Appreciation from './Appreciation.svelte';
  import Origins from './Origins.svelte';
  import ScanStatus from './Scan.svelte';
  import PersonalExport from './PersonalExport.svelte';
  import ProposalsDialog from './ProposalsDialog.svelte';
  import SimilarBooks from './SimilarBooks.svelte';

  let {
    bookId,
    justRead,
    onRead,
    onClose,
    onChanged,
    onOpen,
    onPublication,
  }: {
    bookId: string;
    /** The format that was read until now, which the server may not know yet. */
    justRead?: string;
    onRead: (id: string, format: string, at?: Destination) => void;
    onClose: () => void;
    /** The book is no longer as the list behind shows it. */
    onChanged: () => void;
    onOpen: (id: string) => void;
    /** Shows the issues of a newspaper or a magazine. */
    onPublication: (name: string) => void;
  } = $props();

  let book = $state<BookRecord | null>(null);
  const issue = $derived(book && isPeriodical(book.type) ? book.issue : null);
  const title = $derived(book ? $shownTitle(book) : '');
  /** What its panel asks about. Answers are kept when the rest of the book changes. */
  const checked = $derived.by(() => {
    if (!book) return '';
    const { id, type, completion } = book;
    const now = { ...book };
    return JSON.stringify([
      id,
      type,
      completion.doubts.map((d) => [d, currentValue(now, d.field)]),
    ]);
  });
  let error = $state('');
  // Its parts tell what they would lose if another book took their place, or none.
  const held = losses();
  holdView(() => held.size > 0 && 'changes');
  const close = (): void => unsaved.leave(onClose);
  const open = (id: string): void => unsaved.leave(() => onOpen(id));
  const read = (format: string, at?: Destination): void =>
    unsaved.leave(() => onRead(bookId, format, at));
  let editing = $state(false);
  let completing = $state(false);
  /** The articles are being edited. */
  let listing = $state(false);
  let trashing = $state(false);
  let cleaning = $state(false);
  let panel = $state<HTMLElement>();
  let addFormats = $state<AddFormats>();
  /** Files are being given to the book. */
  let adding = $state(false);
  /** Files are dragged over the drawer. */
  let over = $state(false);
  let overFormat = $state<string>();
  const overText = $derived.by(() => {
    if (!book) return '';
    if (!book.can_write) return $fill($t('drop_refused'), { name: book.library });
    const has = book.formats.some((f) => f.format === overFormat);
    const key = !overFormat ? 'format_drop' : has ? 'format_drop_replace' : 'format_drop_add';
    return $fill($t(key), { format: overFormat ?? '', name: title });
  });

  /** Tags shown at first, when there are many. */
  const SOME_TAGS = 8;
  let allTags = $state(false);
  let allText = $state(false);
  let blurb = $state<HTMLElement>();
  /** The description is longer than what is shown at first. */
  let long = $state(false);

  const PENCIL = 'M4 20h4L18 10l-4-4L4 16v4zM13 7l4 4';
  const SPARKLES =
    'M11 4l1.8 5.2L18 11l-5.2 1.8L11 18l-1.8-5.2L4 11l5.2-1.8zM19 3v4M17 5h4M19 17v4M17 19h4';
  const BIN = 'M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5';
  const MOVE = 'M4 5h7v14H4zM14 12h7M18 8l4 4-4 4';
  const DOWNLOAD = 'M12 3v11M8 10l4 4 4-4M5 20h14';

  /** The book on screen, still known while the drawer closes. */
  let latest = '';
  $effect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const release = holdPage();
    const drawer = untrack(() => panel);
    return () => {
      release();
      // It takes a moment to slide away: what was opened in the meantime keeps the focus.
      const now = document.activeElement;
      if (now && now !== document.body && !drawer?.contains(now)) return;
      // Back from the reader, the list is a new one: its book takes the focus.
      const known = previous?.isConnected && previous !== document.body;
      const from = known
        ? previous
        : document.querySelector<HTMLElement>(`[data-book="${CSS.escape(latest)}"]`);
      from?.focus({ preventScroll: true });
    };
  });

  // Also when another book is picked: what had the focus is gone.
  $effect(() => {
    latest = bookId;
    panel?.focus({ preventScroll: true });
  });

  function onKeydown(e: KeyboardEvent): void {
    // The dialog above the drawer comes first, and handles its own keys.
    if (e.defaultPrevented || dialogs.any) return;
    if (e.key === 'Escape') close();
    else keepFocus(e, panel);
  }

  // The drawer shows one book at a time; the id changes when a similar one is picked.
  $effect(() => {
    error = '';
    book = null;
    allTags = false;
    allText = false;
    picked = '';
    // Its dialogs are about the book before.
    editing = false;
    completing = false;
    listing = false;
    cleaning = false;
    const id = bookId;
    api.book(id).then(
      (b) => {
        if (id === bookId) book = b;
      },
      (e) => {
        if (id === bookId) error = $explain(e);
      },
    );
  });

  let gone = false;
  $effect(() => () => {
    gone = true;
  });

  /** Tells what failed about a book, which may no longer be on screen. */
  function failed(id: string, name: string, e: unknown): void {
    if (id === bookId && !gone) error = $explain(e);
    else notices.add({ text: `${name}${$t('colon')} ${$explain(e)}`, error: true });
  }

  async function onSaved(id: string): Promise<void> {
    if (id === bookId) {
      editing = false;
      completing = false;
    }
    coverReplaced(id);
    onChanged();
    await reload(id);
  }

  /** Shows a book as it is now, if it is still on screen. */
  async function reload(id: string): Promise<void> {
    const name = title;
    try {
      const now = await api.book(id);
      if (id === bookId) book = now;
    } catch (e) {
      if (id === bookId) failed(id, name, e);
    }
  }

  // Many books were changed, and this one may be among them. Those that moved leave the screen.
  let changes = moves.done;
  $effect(() => {
    if (moves.done === changes) return;
    changes = moves.done;
    untrack(() => {
      if (!moves.last.includes(bookId)) void reload(bookId);
    });
  });

  function onEdited(id: string): void {
    coverReplaced(id);
    void onFilesChanged(id);
  }

  async function previousCover(): Promise<void> {
    const [id, name] = [bookId, title];
    error = '';
    try {
      await api.previousCover(id);
      coverReplaced(id);
      await onFilesChanged();
    } catch (e) {
      failed(id, name, e);
    }
  }

  async function onFilesChanged(id = bookId): Promise<void> {
    onChanged();
    await reload(id);
  }

  function onDragOver(e: DragEvent): void {
    // Over a dialog of the drawer, files go nowhere.
    over = hasFiles(e) && !dialogs.any && !adding;
    if (!over) return;
    overFormat = draggedFormat(e);
    // Also when it is refused, so that dropping tells why.
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy';
  }
  function onDrop(e: DragEvent): void {
    const here = over;
    over = false;
    if (!here || !hasFiles(e)) return;
    e.preventDefault();
    if (!book) return;
    if (book.can_write) void addFormats?.add(dropped(e.dataTransfer));
    else notices.add({ text: $fill($t('drop_refused'), { name: book.library }), error: true });
  }

  async function setStatus(status: Status): Promise<void> {
    error = '';
    if (!book) return;
    const changed = book;
    const [name, before] = [title, changed.status];
    changed.status = status;
    try {
      await api.setStatus(changed.id, status);
      onChanged();
    } catch (e) {
      changed.status = before;
      failed(changed.id, name, e);
    }
  }

  function move(): void {
    if (book) moves.choose({ id: bookId, title, library_id: book.library_id });
  }

  async function moveToTrash(): Promise<void> {
    const [id, name] = [bookId, title];
    trashing = true;
    try {
      await api.trashBook(id);
      onChanged();
      if (id === bookId && !gone) onClose();
    } catch (e) {
      failed(id, name, e);
    }
    trashing = false;
  }

  /** Custom columns that have a value, ready to display. */
  function customFields(b: BookRecord): { label: string; name: string; text: string }[] {
    return b.custom_columns
      .map((c) => {
        const values = b.custom
          .filter((v) => v.label === c.label)
          .map(({ value }) => {
            if (c.datatype === 'bool') return value === '1' ? $t('yes') : $t('no');
            if (c.datatype === 'rating') return `${Number(value) / 2}/5`;
            if (c.datatype === 'datetime') return value.slice(0, 10);
            if (c.datatype === 'comments') return paragraphs(value).join('\n');
            return value;
          });
        return { label: c.label, name: c.name, text: values.join(', ') };
      })
      .filter((f) => f.text);
  }

  /** Who did what in a comic. */
  function credits(b: BookRecord): { role: string; names: string }[] {
    if (!isComic(b.type) || !Object.keys(b.roles).length) return [];
    const all = [...roles.map((role) => [role, b.roles[role] ?? []] as const)];
    return [...all, ['none', withoutRole(b)] as const]
      .filter(([, names]) => names.length)
      .map(([role, names]) => ({ role, names: names.join(', ') }));
  }

  async function download({ format, name }: { format: string; name: string }): Promise<void> {
    const id = bookId;
    try {
      const blob = await authBlob(`/books/${id}/formats/${format}`);
      saveBlob(blob, `${name}.${format.toLowerCase()}`);
    } catch (e) {
      failed(id, name, e);
    }
  }

  /** The formats the reader can open, in the order the server gives them. */
  const openable = $derived(
    (book?.formats ?? []).filter((f) => readerOf(f.format) && !f.unreadable),
  );
  /** The one chosen in the menu of the button that reads. */
  let picked = $state('');
  /** What this button opens: the format last read, or the first one. */
  const chosen = $derived(
    [picked, justRead, book?.last_format]
      .map((format) => openable.find((f) => f.format === format))
      .find(Boolean) ?? openable[0],
  );
  const description = $derived(paragraphs(book?.comments ?? ''));
  const tags = $derived(book?.tags ?? []);
  /** One more would take the place of the button that shows it. */
  const shownTags = $derived(
    allTags || tags.length <= SOME_TAGS + 1 ? tags : tags.slice(0, SOME_TAGS),
  );

  $effect(() => {
    void description;
    if (blurb && !allText) long = blurb.scrollHeight > blurb.clientHeight + 1;
  });
</script>

<svelte:window onkeydown={onKeydown} />

{#snippet icon(name: string, path: string, run: () => void, disabled = false)}
  <button class="action action--icon" onclick={run} {disabled} title={name} aria-label={name}>
    <svg viewBox="0 0 24 24" aria-hidden="true"><path d={path} /></svg>
  </button>
{/snippet}

<button
  class="scrim"
  tabindex="-1"
  aria-label={$t('close')}
  onclick={close}
  transition:fade={{ duration: 220 }}
></button>

<div
  class="drawer"
  role="dialog"
  aria-modal="true"
  tabindex="-1"
  bind:this={panel}
  ondragover={onDragOver}
  ondragleave={(e) => {
    if (!panel?.contains(e.relatedTarget as Node | null)) over = false;
  }}
  ondrop={onDrop}
  aria-label={title || $t('loading')}
  transition:fly={{ x: 480, duration: 300, opacity: 1 }}
>
  <div class="drawer__top">
    <span class="drawer__eyebrow">{book?.library ?? ''}</span>
    <button class="icon-btn" onclick={close} aria-label={$t('close')} title={$t('close')}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6L6 18" /></svg>
    </button>
  </div>

  {#if over && overText}
    <p class={['drop', !book?.can_write && 'refused']} role="status">{overText}</p>
  {/if}

  <div class="drawer__body">
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if !book}
      <p class="muted">{$t('loading')}</p>
    {:else}
      <div class="hero">
        <div class="hero__cover">
          <Cover
            bookId={book.id}
            hasCover={book.has_cover}
            alt={title}
            title={$cardTitle(book)}
            by={$byline(book)}
          />
          {#if !book.has_cover}<small class="muted">{$t('cover_made')}</small>{/if}
          {#if book.can_write && book.previous_cover}
            <button class="ghost small" onclick={previousCover}>{$t('cover_previous')}</button>
          {/if}
        </div>
        <div class="hero__meta">
          <h2>{title}</h2>
          {#if issue}
            {#if !issue.title_built}<p class="series">{$byline(book)}</p>{/if}
          {:else if (book.authors ?? []).length}<p class="authors">
              {book.authors.join(', ')}
            </p>{/if}
          {#if book.series && !issue}
            <p class="series">{$inSeries(book)}</p>
          {/if}
          {#if book.calibre_rating}
            <p class="rated" title={$t('calibre_rating')}>
              <span class="sr">{$t('calibre_rating')}{$t('colon')} {book.calibre_rating}/5</span>
              <span aria-hidden="true">
                {#each [1, 2, 3, 4, 5] as n (n)}<span class={n <= book.calibre_rating ? '' : 'off'}>
                    ★
                  </span>{/each}
              </span>
            </p>
          {/if}
        </div>
      </div>

      <div class="actions">
        {#if openable.length}
          {const several = $derived(openable.length > 1)}
          <div class={['read', several && 'read--several']}>
            <button
              class="action action--read"
              onclick={() => read(chosen.format)}
              aria-label={several ? `${$t('read')}, ${chosen.format}` : undefined}
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 4l13 8-13 8z" /></svg>
              {$t('read')}{several ? ` · ${chosen.format}` : ''}
            </button>
            {#if several}
              <Menu
                label={$t('read_choose')}
                title={$t('read_choose')}
                class="read__choose"
                items={openable.map(({ format }) => ({
                  label: format,
                  run: () => (picked = format),
                  chosen: format === chosen.format,
                }))}
              >
                {#snippet trigger()}
                  <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 8h14l-7 9z" /></svg>
                {/snippet}
              </Menu>
            {/if}
          </div>
        {/if}
        {#if book.can_write}
          {@render icon($t('edit_metadata'), PENCIL, () => (editing = true))}
          {#if book.sources.length}
            {@render icon($t('src_complete'), SPARKLES, () => (completing = true))}
          {/if}
          {@render icon($t('move_to'), MOVE, move)}
          {@render icon($t('move_to_trash'), BIN, moveToTrash, trashing)}
        {/if}
      </div>

      {#if book.offers?.length}
        <div class="find">
          <Menu
            label={$t('find_on')}
            class="ghost small"
            start
            items={book.offers.map(({ name, url }) => ({ label: name, href: url }))}
          >
            {#snippet trigger()}{$t('find_on')}{/snippet}
          </Menu>
        </div>
      {/if}

      {#if book.can_write}
        {#if book.completion.state === 'waiting'}
          <p class="muted waiting">{$t('completion_book_waiting')}</p>
        {:else if book.completion.doubts.length}
          {#key checked}<CheckBook {book} onDone={onFilesChanged} onOpen={open} />{/key}
        {/if}
      {/if}

      <dl class="facts">
        <div>
          <dt>{$t('type')}</dt>
          <dd>{$t(`type_${book.type}`)}</dd>
        </div>
        {#if issue}
          {#if issue.publication}
            {const { publication } = $derived(issue)}
            <div>
              <dt>{$tFor('series', book.type)}</dt>
              <dd>
                <button
                  class="link"
                  title={$t('show_issues')}
                  onclick={() => unsaved.leave(() => onPublication(publication!))}
                >
                  {publication}
                </button>
              </dd>
            </div>
          {/if}
          {#if issue.issn}
            <div>
              <dt>{$t('issn')}</dt>
              <dd>{issue.issn}</dd>
            </div>
          {/if}
          {#if issue.frequency}
            <div>
              <dt>{$t('frequency')}</dt>
              <dd>{$t(`frequency_${issue.frequency}`)}</dd>
            </div>
          {/if}
          {#if issue.number}
            <div>
              <dt>{$t('issue_number')}</dt>
              <dd>{issue.number}</dd>
            </div>
          {/if}
          {#if issue.date}
            <div>
              <dt>{$t('published')}</dt>
              <dd>{$issueDate(issue.date)}</dd>
            </div>
          {/if}
          {#if issue.edition}
            <div>
              <dt>{$t('issue_edition')}</dt>
              <dd>{issue.edition}</dd>
            </div>
          {/if}
        {/if}
        {#each credits(book) as { role, names } (role)}
          <div>
            <dt>{$t(`role_${role}`)}</dt>
            <dd>{names}</dd>
          </div>
        {/each}
        <div>
          <dt>{$t('reading_status')}</dt>
          <dd>
            <ChipSelect>
              <select
                class={['chip', book.status !== 'unread' && 'on']}
                bind:value={() => book?.status, (status) => status && setStatus(status)}
                aria-label={$t('reading_status')}
              >
                {#each ['unread', 'reading', 'read'] as status (status)}
                  <option value={status}>{$t(`status_${status}`)}</option>
                {/each}
              </select>
            </ChipSelect>
          </dd>
        </div>
        {#if book.publisher}
          <div>
            <dt>{$t('publisher')}</dt>
            <dd>{book.publisher}</dd>
          </div>
        {/if}
        {#if book.pubdate && !issue}
          <div>
            <dt>{$t('published')}</dt>
            <dd>{$issueDate(book.pubdate)}</dd>
          </div>
        {/if}
        {#if (book.languages ?? []).length}
          <div>
            <dt>{$t('languages')}</dt>
            <dd>{book.languages.map($languageName).join(', ')}</dd>
          </div>
        {/if}
        {#each customFields(book) as f (f.label)}
          <div>
            <dt>{f.name}</dt>
            <dd class="text">{f.text}</dd>
          </div>
        {/each}
        {#if (book.identifiers ?? []).length}
          <div>
            <dt>{$t('identifiers')}</dt>
            <dd>
              {#each book.identifiers as { type, val } (type)}
                <span class="identifier"><span class="type">{type}</span> {val}</span>
              {/each}
            </dd>
          </div>
        {/if}
      </dl>

      {#if tags.length}
        <section>
          <h3>{$t('tags')}</h3>
          <div class="tags">
            {#each shownTags as tag (tag)}<span class="tag">{tag}</span>{/each}
            {#if shownTags.length < tags.length}
              <button class="tag more" onclick={() => (allTags = true)}>
                <span class="sr">{$t('show_more')}</span> +{tags.length - shownTags.length}
              </button>
            {/if}
          </div>
        </section>
      {/if}

      {#if description.length}
        <section>
          <h3>{$t('comments')}</h3>
          {#if ['ai', 'ai_alone'].includes(book.completion.origins.comments?.origin ?? '')}
            <p class="muted by-ai">
              {$t('written_by_ai')}{#if !book.completion.origins.comments?.confirmed}{$t(
                  'written_by_ai_check',
                )}{/if}
            </p>
          {/if}
          <div class={['blurb', !allText && 'cut', long && 'long']} bind:this={blurb}>
            {#each description as text, i (i)}<p>{text}</p>{/each}
          </div>
          {#if long}
            <button class="link" aria-expanded={allText} onclick={() => (allText = !allText)}>
              {$t(allText ? 'show_less' : 'show_more')}
            </button>
          {/if}
        </section>
      {/if}

      <Origins {book} onUndone={onEdited} />

      {#if (book.formats ?? []).length || book.can_write}
        <section>
          <h3>{$t('formats')}</h3>
          <ul class="files">
            {#each book.formats as f (f.format)}
              <li>
                <span class="file">{f.format}</span>
                {#if f.size}
                  <span class="size">{$fileSize(f.size)}</span>
                {/if}
                {#if openable.includes(f) && f !== openable[0]}
                  <button class="link" onclick={() => read(f.format)}>
                    {$t('read')}<span class="sr"> {f.format}</span>
                  </button>
                {/if}
                {#if book.can_download}
                  {@render icon(`${$t('download')} ${f.format}`, DOWNLOAD, () => download(f))}
                {/if}
                {#if f.unreadable}
                  <p class="muted unreadable">{$t(`file_${f.unreadable}`)}</p>
                {/if}
              </li>
            {/each}
          </ul>
          {#if book.scan}{#key book}<ScanStatus {book} scan={book.scan} />{/key}{/if}
          {#if book.can_write}
            <AddFormats
              bind:this={addFormats}
              bind:busy={adding}
              {book}
              onChanged={onFilesChanged}
            />
          {/if}
          {#if book.can_manage && book.formats.length}
            <button class="link" onclick={() => (cleaning = true)}>{$t('cleaning')}…</button>
          {/if}
        </section>
      {/if}

      <Contents
        {book}
        readable={openable.map((f) => f.format)}
        bind:editing={listing}
        onRead={read}
        {onChanged}
      />

      <Appreciation
        bookId={book.id}
        formats={(book.formats ?? []).map((f) => f.format)}
        {onChanged}
      />
      <PersonalExport {book} />

      <SimilarBooks bookId={book.id} onOpen={open} />
    {/if}
  </div>
</div>

{#if book && editing}
  <EditBookDialog {book} onClose={() => (editing = false)} {onSaved} {onEdited} />
{/if}
{#if book && cleaning}
  <CleaningDialog
    libraryId={book.library_id}
    books={[bookId]}
    only={{ id: bookId, title }}
    onClose={() => {
      cleaning = false;
      void onFilesChanged();
    }}
    onOpen={(id) => {
      cleaning = false;
      if (id !== bookId) open(id);
    }}
  />
{/if}
{#if book && completing}
  <ProposalsDialog {book} onClose={() => (completing = false)} {onSaved} {onEdited} />
{/if}

<style>
  .drop {
    position: absolute;
    inset: var(--space-2);
    z-index: 2;
    display: grid;
    place-items: center;
    margin: 0;
    padding: var(--space-4);
    border: 3px dashed var(--accent);
    border-radius: var(--radius);
    background: color-mix(in srgb, var(--accent) 12%, var(--surface));
    font-weight: var(--weight-bold);
    text-align: center;
    overflow-wrap: anywhere;
    pointer-events: none;
  }
  .drop.refused {
    border-color: var(--danger);
    background: color-mix(in srgb, var(--danger) 12%, var(--surface));
    color: var(--danger);
  }
  .scrim {
    position: fixed;
    inset: 0;
    z-index: 40;
    border: none;
    border-radius: 0;
    backdrop-filter: blur(2px);
    cursor: default;
  }
  /* It is a button, but does not look like one, even when hovered. */
  .scrim,
  .scrim:is(:hover, :active):not(:disabled) {
    background: var(--scrim);
    transform: none;
  }

  .drawer {
    position: fixed;
    inset: 0 0 var(--footer-h) auto;
    width: min(460px, 94vw);
    z-index: 50;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border-left: 1px solid var(--line);
    box-shadow: var(--shadow-lg);
    outline: none;
  }
  .drawer__top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line-soft);
  }
  .drawer__eyebrow {
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .icon-btn {
    flex: 0 0 auto;
    width: 2rem;
    height: 2rem;
    padding: 0;
    display: grid;
    place-items: center;
    color: var(--muted);
    border-radius: var(--radius-sm);
  }
  .icon-btn svg {
    width: 1.1rem;
    height: 1.1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .drawer__body {
    flex: 1;
    overflow-y: auto;
    overscroll-behavior: contain;
    scrollbar-color: var(--faint) transparent;
    padding: var(--space-5) var(--space-5) var(--space-8);
  }

  .hero {
    display: flex;
    gap: var(--space-4);
  }
  .hero__cover {
    flex: 0 0 auto;
    width: 132px;
  }
  .hero__cover :global(.cover) {
    width: 100%;
    height: auto;
    aspect-ratio: 2 / 3;
    border-radius: var(--radius-sm);
    box-shadow: var(--shadow-cover);
  }
  .hero__meta {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .hero__meta h2 {
    margin: 0 0 var(--space-0);
    font-family: var(--font-serif);
    font-weight: var(--weight-medium);
    font-size: var(--text-xl);
    line-height: var(--leading-tight);
  }
  .authors {
    margin: 0;
    color: var(--muted);
  }
  .series {
    margin: var(--space-1) 0 0;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .rated {
    margin: var(--space-2) 0 0;
    color: var(--star);
    letter-spacing: 1px;
  }
  .rated .off {
    color: var(--line);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .actions {
    display: flex;
    gap: var(--space-2);
    margin: var(--space-5) 0 0;
  }
  .action {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
  }
  .action svg {
    width: 1rem;
    height: 1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .action--icon {
    flex: none;
    width: 2.6rem;
    height: 2.6rem;
    padding: 0;
    color: var(--muted);
  }
  .action--icon:hover:not(:disabled) {
    color: var(--accent);
  }
  .read {
    display: flex;
    flex: 1;
  }
  .action--read {
    flex: 1;
    background: var(--accent);
    color: var(--accent-ink);
    border-color: var(--accent);
    font-weight: var(--weight-medium);
  }
  .action--read svg {
    fill: currentColor;
    stroke: none;
  }
  .action--read:hover:not(:disabled) {
    background: var(--accent-strong);
    border-color: var(--accent-strong);
    color: var(--accent-ink);
  }

  /* The menu starts with the whole button: from its triangle, it would leave a phone. */
  .read--several {
    position: relative;
  }
  .read--several :global(.anchor) {
    position: static;
  }
  .read--several :global(.menu) {
    right: auto;
    left: 0;
  }
  @media (max-width: 480px) {
    .actions:has(.read--several) {
      flex-wrap: wrap;
    }
    .read--several {
      flex-basis: 100%;
    }
  }
  .read--several > .action--read {
    border-top-right-radius: 0;
    border-bottom-right-radius: 0;
  }
  /* The menu draws this one. */
  .read :global(.read__choose) {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 2.75rem;
    height: 100%;
    padding: 0;
    background: var(--accent);
    color: var(--accent-ink);
    border-color: var(--accent);
    border-left-color: var(--accent-ink);
    border-top-left-radius: 0;
    border-bottom-left-radius: 0;
  }
  .read :global(.read__choose:hover) {
    background: var(--accent-strong);
    color: var(--accent-ink);
  }
  .read :global(.read__choose svg) {
    width: 1rem;
    height: 1rem;
    fill: currentColor;
  }

  .find {
    display: flex;
    margin-top: var(--space-3);
  }

  .waiting {
    margin: var(--space-4) 0 0;
    font-size: var(--text-sm);
  }

  .facts {
    margin: var(--space-4) 0 0;
  }
  .facts > div {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-4);
    min-height: 2.6rem;
    padding: var(--space-1) 0;
    border-bottom: 1px solid var(--line-soft);
    font-size: var(--text-sm);
  }
  .facts dt {
    flex: 0 0 auto;
    max-width: 45%;
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .facts dd {
    min-width: 0;
    margin: 0;
    text-align: right;
    overflow-wrap: anywhere;
  }
  .facts .text {
    white-space: pre-line;
  }
  .identifier {
    display: block;
  }
  .type {
    color: var(--muted);
  }

  /* Every section of the drawer looks the same, those of other components too. */
  section,
  .drawer__body :global(:is(.appreciation, .export, .similar)) {
    margin-top: var(--space-5);
    padding-top: 0;
    border-top: none;
  }
  .drawer__body :global(h3) {
    margin: 0 0 var(--space-2);
    color: var(--muted);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    letter-spacing: 0.06em;
    text-transform: uppercase;
  }
  .drawer__body :global(.appreciation h3:not(:first-child)) {
    margin-top: var(--space-5);
  }
  .drawer__body :global(.books--carousel) {
    scrollbar-width: thin;
  }
  .drawer__body :global(.similar .card) {
    width: 116px;
  }

  .tags {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
  }
  .tag {
    max-width: 100%;
    padding: var(--space-0) var(--space-2);
    border: none;
    border-radius: var(--radius-pill);
    background: var(--accent-weak);
    color: var(--accent);
    font-size: var(--text-xs);
    overflow-wrap: anywhere;
  }
  .more {
    position: relative;
    font-weight: var(--weight-medium);
  }

  .blurb {
    font-size: var(--text-sm);
    line-height: var(--leading-normal);
    overflow-wrap: anywhere;
  }
  .blurb p {
    margin: 0;
  }
  .blurb p + p {
    margin-top: var(--space-2);
  }
  .cut {
    max-height: 9.9em;
    overflow: hidden;
  }
  .cut.long {
    mask-image: linear-gradient(black 60%, transparent);
  }
  .link {
    position: relative;
    padding: var(--space-1) 0;
    border: none;
    background: none;
    color: var(--accent);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .link:hover:not(:disabled) {
    background: none;
    text-decoration: underline;
  }

  .files {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .files li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-4);
    min-height: 2.6rem;
    border-bottom: 1px solid var(--line-soft);
    font-size: var(--text-sm);
  }
  .file {
    flex: 1;
    font-weight: var(--weight-medium);
  }
  .unreadable {
    flex: 1 0 100%;
    margin: 0 0 var(--space-3);
  }
  .size {
    color: var(--muted);
    text-align: right;
  }
  .files .action--icon {
    width: 2.2rem;
    height: 2.2rem;
    border-color: transparent;
    background: none;
  }

  @media (max-width: 760px) {
    .drawer__body {
      padding-inline: var(--space-4);
    }
    .hero__cover {
      width: 108px;
    }
  }
</style>
