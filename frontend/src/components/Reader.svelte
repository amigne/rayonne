<script lang="ts">
  import { onDestroy } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { api, authBlob, type Annotation, type Place, type ReaderSettings } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { notices } from '../lib/notices.svelte';
  import { reloadAt } from '../lib/parts';
  import { passageRange, type Destination } from '../lib/search';
  import { openPartially, type PartialFile } from '../lib/remote';
  import { theme } from '../lib/theme';
  import { inTime } from '../lib/wait';
  import ePub, { type Book, type Contents, type Location, type Rendition } from 'epubjs';
  import ComicPages from './ComicPages.svelte';
  import PartMissing from './PartMissing.svelte';
  import type PdfPages from './PdfPages.svelte';
  import type { PdfLocation } from './PdfPages.svelte';

  let {
    bookId,
    format,
    passage,
    onBack,
  }: {
    bookId: string;
    format: string;
    /** Opens the book here, instead of where the reader was. */
    passage?: Destination;
    onBack: () => void;
  } = $props();

  type Kind = 'epub' | 'pdf' | 'comic' | 'other';

  let container = $state<HTMLDivElement | null>(null);
  let kind = $state<Kind>('other');
  let error = $state('');
  // Comics: number of pages, and first and last pages on screen.
  let pageCount = $state(0);
  let page = $state(0);
  let lastPage = $state(0);
  let startPage = $state(0);
  let comic = $state<ComicPages>();
  let openedPage: number | null = null;
  let settings = $state<ReaderSettings>({ double_page: false, rtl: false });
  // PDFs. The pages are counted from 1 here.
  let pdfFile = $state.raw<PartialFile | null>(null);
  let pdfStart = $state<PdfLocation | null>(null);
  let pdf = $state<PdfPages>();
  let canHighlight = $state(false);
  let annotations = $state<Annotation[]>([]);
  let sharedByOthers = $state<Annotation[]>([]);
  let showPanel = $state(false);
  /** Why the annotations could not be loaded. */
  let unknown = $state('');
  /** Notes that are not saved, by annotation, and why once it failed. */
  const drafts = new SvelteMap<string, { note: string; error: string }>();
  let gone = false;
  onDestroy(() => (gone = true));

  let rendition: Rendition | null = null;
  let epubBook: Book | null = null;
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let unsubTheme: (() => void) | undefined;

  /** A color of `app.css`, for the pages of an EPUB, which cannot read it there. */
  const color = (token: string): string =>
    getComputedStyle(document.documentElement).getPropertyValue(token).trim();

  /**
   * Gives the colours of the theme to the content of an EPUB, which is in a frame that
   * does not see our CSS variables. They are read from the design tokens.
   */
  function applyEpubTheme(): void {
    if (!rendition?.themes) return;
    const [ink, bg, accent] = ['--ink', '--surface', '--accent'].map(color);
    try {
      rendition.themes.register('rayonne', {
        body: { color: `${ink} !important`, background: `${bg} !important` },
        a: { color: `${accent} !important` },
      });
      rendition.themes.select('rayonne');
    } catch {
      /* not ready yet */
    }
  }

  let unsaved: unknown = null;
  // Looking at a passage must not lose the place where the reader was: it is only
  // replaced once pages are turned.
  let looking = $state(false);
  /** Where the reader was, if the book was opened elsewhere. */
  let before = $state<Place | null>(null);

  let finished = false;

  /** `atEnd` tells that the user turned the pages up to the end. */
  function savePos(pos: unknown, atEnd: boolean): void {
    if (looking) return;
    unsaved = pos;
    finished ||= atEnd;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(flushPos, 800);
  }

  /** Saves the position now, for instance before the page is closed. */
  function flushPos(): void {
    clearTimeout(saveTimer);
    if (unsaved === null) return;
    api.putPosition(bookId, format.toUpperCase(), unsaved, finished);
    unsaved = null;
    finished = false;
  }
  onDestroy(flushPos);

  async function waitContainer(): Promise<HTMLElement> {
    for (let i = 0; i < 60; i++) {
      if (container) return container;
      await new Promise((r) => requestAnimationFrame(() => r(null)));
    }
    throw new Error('conteneur indisponible');
  }

  async function loadAnnotations(fmt: string): Promise<void> {
    try {
      const r = await api.annotations(bookId, fmt);
      annotations = r.annotations ?? [];
      sharedByOthers = r.shared ?? [];
      unknown = '';
    } catch (e) {
      unknown = $explain(e);
    }
  }

  async function retryAnnotations(): Promise<void> {
    await loadAnnotations(format.toUpperCase());
    for (const { location } of annotations) {
      if (location?.cfi) applyHighlight(location.cfi);
    }
  }

  function applyHighlight(cfi: string): void {
    try {
      rendition?.annotations?.add('highlight', cfi, {}, undefined, 'rayonne-hl', {
        fill: color('--highlight'),
        'fill-opacity': '0.35',
      });
    } catch {
      /* not a place of this book */
    }
  }

  /** epub.js waits for ever for a place that the book does not have. */
  const DISPLAY_MS = 10_000;
  /** And for ever for some files that are damaged. */
  const OPEN_MS = 60_000;

  /** The last place shown, and whether epub.js is still looking for another one. */
  let shownCfi: string | undefined;
  let isGoing = false;

  async function openEpub(buf: ArrayBuffer, saved: Place | null): Promise<void> {
    const open = ePub(buf);
    epubBook = open;
    const failed = new Promise<never>((_, reject) => open.on('openFailed', reject));
    failed.catch(() => {});
    const el = await waitContainer();
    // Not `ready`, which never comes when the table of contents is missing.
    await inTime(Promise.race([open.opened, failed]), OPEN_MS);
    // epub.js only has it with the table of contents, but always looks into it.
    (open as { pageList?: unknown }).pageList ??= { pageFromCfi: () => -1, destroy() {} };
    const found = passage ? await findPassage(passage).catch(() => null) : null;
    if (epubBook !== open) return;
    // When the user changes the theme.
    unsubTheme = theme.subscribe(() => applyEpubTheme());
    isGoing = true;
    const places = [found, saved?.cfi].filter((place) => typeof place === 'string');
    let shown: string | undefined;
    for (const place of places) {
      looking = place === found;
      before = looking ? saved : null;
      try {
        await displayEpub(open, el, place);
        shown = place;
        break;
      } catch {
        if (epubBook !== open) return;
        rendition?.destroy();
      }
    }
    if (!shown) {
      // The file was replaced since, or it is slow. The place is kept until pages are
      // turned, and can be asked for again.
      looking = places.length > 0;
      before = looking ? saved : null;
      await displayEpub(open, el);
    }
    isGoing = false;
    if (epubBook !== open) return;
    resizing = new ResizeObserver(fit);
    resizing.observe(el);
    if (found && shown === found) markPassage(found);
    for (const a of annotations) {
      if (a.location?.cfi) applyHighlight(a.location.cfi);
    }
  }

  let resizing: ResizeObserver | undefined;

  /** epub.js only follows the size of the window, not that of what is around the book. */
  function fit(): void {
    // Or it would forget the place that it is looking for.
    if (isGoing) return;
    (rendition as { manager?: { resize(): void } } | null)?.manager?.resize();
  }

  /** Goes to a place of the EPUB. Without it, comes back to where it was. */
  async function goToCfi(cfi: string | undefined): Promise<boolean> {
    const [open, el, from] = [epubBook, container, shownCfi];
    if (!open || !el || !rendition) return false;
    error = '';
    const again = isGoing;
    isGoing = true;
    if (again) rendition.destroy();
    const going = again ? displayEpub(open, el, cfi) : inTime(rendition.display(cfi), DISPLAY_MS);
    const mine = rendition;
    try {
      await going;
      if (rendition === mine) isGoing = false;
      fit();
      return true;
    } catch {
      // Unless something else was asked for since.
      if (epubBook !== open || rendition !== mine) return false;
      error = $t('place_lost');
      mine.destroy();
      const back = displayEpub(open, el, from);
      const last = rendition;
      await back.catch((e) => (error = $explain(e)));
      if (rendition === last) isGoing = false;
      fit();
      return false;
    }
  }

  async function displayEpub(open: Book, el: HTMLElement, place?: string): Promise<void> {
    rendition = open.renderTo(el, {
      width: '100%',
      height: '100%',
      spread: settings.double_page ? 'auto' : 'none',
    });
    applyEpubTheme();
    let opened: string | undefined;
    rendition.on('relocated', (loc: Location) => {
      const cfi = loc?.start?.cfi;
      if (!cfi) return;
      opened ??= cfi;
      shownCfi = cfi;
      savePos({ cfi }, loc.atEnd === true && cfi !== opened);
    });
    // Selecting text highlights it.
    rendition.on('selected', (cfiRange: string, contents: Contents) => {
      const text = contents?.window?.getSelection()?.toString()?.trim() ?? '';
      void addHighlight(cfiRange, text);
      try {
        contents.window.getSelection()?.removeAllRanges();
      } catch {
        /* ignore */
      }
    });
    // Shows the highlighted passages again in each section.
    rendition.on('rendered', () => {
      applyEpubTheme();
      for (const a of annotations) {
        if (a.location?.cfi) applyHighlight(a.location.cfi);
      }
    });
    const failed = new Promise((_, reject) => rendition?.on('displayerror', reject));
    const shown = Promise.race([rendition.display(place), failed]);
    await inTime(shown, place ? DISPLAY_MS : OPEN_MS);
  }

  /** Address of a passage, for epub.js. */
  async function findPassage(p: Destination): Promise<string | null> {
    const open = epubBook;
    if (!open) return null;
    await open.opened;
    const section = open.spine.get(p.location.spine ?? 0);
    if (!section) return null;
    if (p.length === undefined) {
      return section.href + (p.location.anchor ? `#${p.location.anchor}` : '');
    }
    const html = await section.load(open.load.bind(open));
    const body = html.querySelector('body');
    const range = body && passageRange(body, p.location.offset ?? 0, p.length);
    return range ? section.cfiFromRange(range) : section.href;
  }

  function markPassage(cfi: string): void {
    if (!cfi.startsWith('epubcfi')) return;
    rendition?.annotations.add('underline', cfi, {}, undefined, 'rayonne-found', {
      stroke: 'none',
      fill: getComputedStyle(document.documentElement).getPropertyValue('--accent').trim(),
      'fill-opacity': '0.2',
    });
  }

  function showPdf(at: Place | null): void {
    if (at?.page) pdf?.show({ ...at, page: at.page });
  }

  async function resume(): Promise<void> {
    // The place is still there if it cannot be shown.
    if (kind === 'epub' && !(await goToCfi(before?.cfi))) return;
    looking = false;
    if (kind === 'pdf') showPdf(before);
    else if (kind === 'comic') void comic?.show(before?.page ?? 0);
    before = null;
  }

  function reload(): void {
    flushPos();
    reloadAt({ bookId, format, passage });
  }

  function openPdf(file: PartialFile, saved: Place | null): void {
    if (passage?.location.page) {
      looking = true;
      before = saved;
      pdfStart = { page: passage.location.page };
    } else {
      pdfStart = saved?.page ? { ...saved, page: saved.page } : null;
    }
    pdfFile = file;
  }

  function onPdfTurn(at: PdfLocation, count: number, moved: boolean, atEnd: boolean): void {
    page = at.page;
    pageCount = count;
    if (moved) looking = false;
    savePos(at, moved && atEnd);
  }

  async function highlightPdf(): Promise<void> {
    for (const { location, excerpt } of pdf?.takeSelection() ?? []) {
      await annotate(location, excerpt, 'yellow');
    }
  }

  async function annotate(
    location: Place,
    excerpt: string | null,
    color: string,
  ): Promise<boolean> {
    error = '';
    try {
      const fmt = format.toUpperCase();
      const r = await api.createAnnotation(bookId, {
        format: fmt,
        location,
        excerpt: excerpt ?? undefined,
        color,
      });
      annotations = [
        ...annotations,
        { id: r.id, format: fmt, location, excerpt, note: null, color, shared: false },
      ];
      return true;
    } catch (e) {
      error = $explain(e);
      return false;
    }
  }

  async function addHighlight(cfi: string, excerpt: string): Promise<void> {
    if (await annotate({ cfi }, excerpt, 'yellow')) applyHighlight(cfi);
  }

  function bookmarkPage(): void {
    void annotate({ page }, null, 'blue');
  }

  function goTo(a: Annotation): void {
    if (kind === 'epub' && a.location?.cfi) {
      void goToCfi(a.location.cfi);
    } else if (kind === 'comic' && typeof a.location?.page === 'number') {
      void comic?.show(a.location.page);
    } else if (kind === 'pdf' && a.location?.page) {
      showPdf(a.location);
    }
  }

  async function removeAnnotation(a: Annotation): Promise<void> {
    try {
      await api.deleteAnnotation(a.id);
      annotations = annotations.filter((x) => x.id !== a.id);
      if (a.location?.cfi) {
        try {
          rendition?.annotations?.remove(a.location.cfi, 'highlight');
        } catch {
          /* ignore */
        }
      }
    } catch (e) {
      error = $explain(e);
    }
  }

  async function saveNote(a: Annotation, note: string): Promise<void> {
    const draft = { note, error: '' };
    drafts.set(a.id, draft);
    try {
      await api.updateAnnotation(a.id, { note, color: a.color });
      a.note = note;
      // Unless it was changed again in the meantime.
      if (drafts.get(a.id) === draft) drafts.delete(a.id);
    } catch (e) {
      const why = $explain(e);
      if (gone) {
        const text = `${$t('note_not_saved')} ${why} «\u00a0${note}\u00a0»`;
        notices.add({ text, error: true });
      } else if (drafts.get(a.id) === draft) {
        drafts.set(a.id, { note, error: why });
      }
    }
  }

  async function share(a: Annotation, box: HTMLInputElement): Promise<void> {
    const shared = box.checked;
    error = '';
    // The one that was just typed may still be on its way.
    const draft = drafts.get(a.id);
    const note = draft?.note ?? a.note;
    try {
      await api.updateAnnotation(a.id, { note, color: a.color, shared });
      a.shared = shared;
      a.note = note;
      if (draft && drafts.get(a.id) === draft) drafts.delete(a.id);
    } catch (e) {
      box.checked = !shared;
      error = $explain(e);
    }
  }

  $effect(() => {
    let cancelled = false;
    const leaving = new AbortController();
    const fmt = format.toUpperCase();
    kind =
      fmt === 'EPUB'
        ? 'epub'
        : fmt === 'PDF'
          ? 'pdf'
          : fmt === 'CBZ' || fmt === 'CBR'
            ? 'comic'
            : 'other';

    (async () => {
      if (kind === 'other') return;
      try {
        const [content, saved, kept] = await Promise.all([
          kind === 'comic'
            ? api.comicPages(bookId, fmt)
            : kind === 'pdf'
              ? openPartially(`/books/${bookId}/formats/${fmt}/read`, leaving.signal)
              : authBlob(`/books/${bookId}/formats/${fmt}/read`),
          // Without it, the book would open at its start, and the place would be lost.
          api.getPosition(bookId, fmt).then((r) => r.position),
          api
            .readerSettings(bookId)
            .then((r) => r.settings)
            .catch(() => null),
        ]);
        if (cancelled) return;
        settings = kept ?? { double_page: kind === 'epub', rtl: false };
        await loadAnnotations(fmt);
        if (cancelled) return;
        if (content instanceof Blob) {
          await openEpub(await content.arrayBuffer(), saved);
        } else if ('read' in content) {
          openPdf(content, saved);
        } else {
          const wanted = passage?.location.page;
          if (wanted) {
            looking = true;
            before = saved;
          }
          startPage = Math.min(wanted ? wanted - 1 : (saved?.page ?? 0), content.pages - 1);
          pageCount = content.pages;
        }
      } catch (e) {
        if (!cancelled) error = $explain(e);
      }
    })();

    return () => {
      cancelled = true;
      leaving.abort();
      unsubTheme?.();
      unsubTheme = undefined;
      resizing?.disconnect();
      try {
        rendition?.destroy?.();
        epubBook?.destroy?.();
      } catch {
        /* ignore */
      }
      epubBook = null;
    };
  });

  function turnPage(forward: boolean): void {
    looking = false;
    if (kind === 'epub') void (forward ? rendition?.next?.() : rendition?.prev?.());
    else if (kind === 'comic') void (forward ? comic?.next() : comic?.previous());
    else if (kind === 'pdf') (forward ? pdf?.next : pdf?.previous)?.();
  }

  function onKeydown(e: KeyboardEvent): void {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if (e.target instanceof HTMLInputElement) return;
    turnPage((e.key === 'ArrowRight') !== (kind === 'comic' && settings.rtl));
  }

  function changeSettings(change: Partial<ReaderSettings>): void {
    settings = { ...settings, ...change };
    api.saveReaderSettings(bookId, settings).catch(() => {});
    if (kind === 'epub' && rendition) {
      const cfi = rendition.location?.start?.cfi;
      rendition.spread(settings.double_page ? 'auto' : 'none');
      // As epub.js itself does when the direction changes.
      (rendition as Rendition & { manager?: { clear(): void } }).manager?.clear();
      void rendition.display(cfi);
    }
  }
</script>

<svelte:window onkeydown={onKeydown} onpagehide={flushPos} />

{#snippet jump(a: Annotation)}
  <button class="anno-go" onclick={() => goTo(a)}>
    {#if a.excerpt}“{a.excerpt.slice(0, 80)}”{:else if typeof a.location?.page === 'number'}★ {$t(
        'page',
      )}
      {a.location.page + (kind === 'comic' ? 1 : 0)}{:else}↪{/if}
  </button>
{/snippet}

<section class="reader">
  {#snippet label(icon: string, text: string, both = false)}
    <span class={['icon', { both }]} aria-hidden="true">{icon}</span>
    <span class="text">{text}</span>
  {/snippet}

  <div class="reader__bar">
    <button onclick={onBack}>{@render label('←', $t('back'), true)}</button>
    {#if kind === 'epub'}
      <button onclick={() => turnPage(false)}>{@render label('‹', $t('prev'))}</button>
      <button onclick={() => turnPage(true)}>{@render label('›', $t('next'))}</button>
      {#if before?.cfi}
        <button onclick={resume}>{@render label('↩', $t('resume_reading'))}</button>
      {/if}
      <span class="muted hint">{$t('select_to_highlight')}</span>
    {:else if kind === 'comic' && pageCount}
      <button onclick={() => turnPage(false)} disabled={page <= 0}>
        {@render label('‹', $t('prev'))}
      </button>
      <span>
        <span class="text">{$t('page')}</span>
        {page + 1}{lastPage > page ? `–${lastPage + 1}` : ''} / {pageCount}
      </span>
      <button onclick={() => turnPage(true)} disabled={lastPage >= pageCount - 1}>
        {@render label('›', $t('next'))}
      </button>
      <button onclick={bookmarkPage}>{@render label('★', $t('bookmark_page'), true)}</button>
      {#if before}
        <button onclick={resume}>{@render label('↩', $t('resume_reading'))}</button>
      {/if}
    {:else if kind === 'pdf' && pageCount}
      <button onclick={() => turnPage(false)} disabled={page <= 1}>
        {@render label('‹', $t('prev'))}
      </button>
      <span><span class="text">{$t('page')}</span> {page} / {pageCount}</span>
      <button onclick={() => turnPage(true)} disabled={page >= pageCount}>
        {@render label('›', $t('next'))}
      </button>
      <button aria-label={$t('zoom_out')} title={$t('zoom_out')} onclick={() => pdf?.zoom(false)}>
        −
      </button>
      <button aria-label={$t('zoom_in')} title={$t('zoom_in')} onclick={() => pdf?.zoom(true)}>
        +
      </button>
      <button onclick={bookmarkPage}>{@render label('★', $t('bookmark_pdf_page'), true)}</button>
      <!-- Pressing the button must not drop the selection. -->
      <button
        disabled={!canHighlight}
        onpointerdown={(e) => e.preventDefault()}
        onclick={highlightPdf}
      >
        {@render label('✎', $t('highlight'))}
      </button>
      {#if before}
        <button onclick={resume}>{@render label('↩', $t('resume_reading'))}</button>
      {/if}
    {/if}
    {#if kind === 'epub' || (kind !== 'other' && pageCount)}
      <span class="spacer"></span>
      <button
        class={settings.double_page ? 'active' : ''}
        aria-pressed={settings.double_page}
        onclick={() => changeSettings({ double_page: !settings.double_page })}
      >
        {@render label('◫', $t('double_page'))}
      </button>
      {#if kind === 'comic'}
        <button
          class={settings.rtl ? 'active' : ''}
          aria-pressed={settings.rtl}
          title={$t('manga_hint')}
          onclick={() => changeSettings({ rtl: !settings.rtl })}
        >
          {$t('manga')}
        </button>
      {/if}
      <button class={showPanel ? 'active' : ''} onclick={() => (showPanel = !showPanel)}>
        {@render label('☰', $t('annotations'))} ({annotations.length})
      </button>
    {/if}
  </div>

  {#if error}<p class="error">{error}</p>{/if}
  {#if unknown}
    <p class="error" role="alert">
      {$t('annotations_missing')}
      {unknown}
      <button onclick={retryAnnotations}>{$t('part_retry')}</button>
    </p>
  {/if}

  <div class="reader__body">
    <div class="reader__main">
      {#if kind === 'epub'}
        <div class="reader__epub" bind:this={container}></div>
      {:else if kind === 'pdf'}
        {#if pdfFile}
          {#await import('./PdfPages.svelte')}
            <p class="muted">{$t('loading')}</p>
          {:then { default: Pages }}
            <Pages
              bind:this={pdf}
              file={pdfFile}
              start={pdfStart}
              found={passage?.text
                ?.map((piece) => piece.text)
                .join('')
                .replace(/\s/g, '')}
              double={settings.double_page}
              highlights={[...annotations, ...sharedByOthers].map(({ id, location }) => ({
                id,
                location,
              }))}
              onTurn={onPdfTurn}
              onSelect={(selected) => (canHighlight = selected)}
              onReload={reload}
            />
          {:catch reason}
            <PartMissing error={reason} text={$t('pdf_reader_missing')} onReload={reload} />
          {/await}
        {:else if !error}
          <p class="muted">{$t('loading')}</p>
        {/if}
      {:else if kind === 'comic'}
        {#if pageCount}
          <ComicPages
            bind:this={comic}
            {bookId}
            format={format.toUpperCase()}
            count={pageCount}
            start={startPage}
            double={settings.double_page}
            rtl={settings.rtl}
            onTurn={(from, to) => {
              // Also when the page itself is touched to turn it.
              if (openedPage === null) openedPage = from;
              else if (from !== openedPage) looking = false;
              page = from;
              lastPage = to;
              savePos({ page }, page !== startPage && lastPage >= pageCount - 1);
            }}
          />
        {/if}
      {:else}
        <p class="muted">{$t('cannot_read')}</p>
      {/if}
    </div>

    {#if showPanel && kind !== 'other'}
      <aside class="reader__panel">
        <h3>{$t('annotations')}</h3>
        {#if annotations.length === 0}
          {#if !unknown}<p class="muted">{$t('no_annotations')}</p>{/if}
        {:else}
          <ul>
            {#each annotations as a (a.id)}
              {const unsaid = $derived(drafts.get(a.id))}
              <li>
                {@render jump(a)}
                <input
                  class="anno-note"
                  placeholder={$t('note_ph')}
                  aria-label={$t('note_ph')}
                  value={unsaid?.note ?? a.note ?? ''}
                  onchange={(e) => saveNote(a, (e.currentTarget as HTMLInputElement).value)}
                />
                {#if unsaid?.error}
                  <p class="error anno-text" role="alert">
                    {$t('note_not_saved')}
                    {unsaid.error}
                    <button onclick={() => saveNote(a, unsaid.note)}>{$t('part_retry')}</button>
                  </p>
                {/if}
                <label class="anno-share">
                  <input
                    type="checkbox"
                    checked={a.shared}
                    onchange={(e) => share(a, e.currentTarget)}
                  />
                  {$t('share')}
                </label>
                <button class="ghost" onclick={() => removeAnnotation(a)}>{$t('delete')}</button>
              </li>
            {/each}
          </ul>
        {/if}
        {#if sharedByOthers.length}
          <h3 class="anno-others">{$t('shared_by_others')}</h3>
          <ul>
            {#each sharedByOthers as a (a.id)}
              <li>
                {@render jump(a)}
                {#if a.note}<span class="anno-text">{a.note}</span>{/if}
                <span class="muted anno-text">{a.user ?? $t('a_reader')}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </aside>
    {/if}
  </div>
</section>
