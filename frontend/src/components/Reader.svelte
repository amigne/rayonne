<script lang="ts">
  import { onDestroy } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import {
    api,
    ApiError,
    isFinal,
    type Annotation,
    type Place,
    type ReaderSettings,
  } from '../lib/api';
  import { isComic, type DocumentType } from '../lib/browse.svelte';
  import { dialogs } from '../lib/dialogs.svelte';
  import { download, type Received } from '../lib/download';
  import { EpubView, type EpubEvents } from '../lib/epub';
  import { openBook, type EpubFiles } from '../lib/epub-files';
  import { readerOf } from '../lib/formats';
  import { hidden } from '../lib/hidden.svelte';
  import { explain, t } from '../lib/i18n';
  import { notices } from '../lib/notices.svelte';
  import { reloadAt } from '../lib/parts';
  import { passageRange, type Destination } from '../lib/search';
  import { openPartially, type PartialFile } from '../lib/remote';
  import { shownTheme } from '../lib/theme';
  import { holdPage } from '../lib/unsaved.svelte';
  import type { Book } from 'epubjs';
  import ComicPages from './ComicPages.svelte';
  import PartMissing from './PartMissing.svelte';
  import Question from './Question.svelte';
  import type PdfPages from './PdfPages.svelte';
  import type { PdfLocation } from './PdfPages.svelte';
  import Waiting from './Waiting.svelte';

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
  /** The book could not be opened, for a reason that can pass. */
  let canRetry = $state(false);
  let attempt = $state(0);
  /** A part of the EPUB that did not come. */
  let cut = $state.raw<{ text: string; again: () => void } | null>(null);
  /** A page of the EPUB or of the comic is on screen. */
  let ready = $state(false);
  /** The part of the EPUB that came, until it is whole. */
  let received = $state.raw<Received | null>(null);
  /** Between two questions about it. */
  const MADE_AGAIN = 2000;
  /** The server makes what it will send. */
  let preparing = $state(false);
  let opening = $state(false);
  const stage = $derived(
    $t(ready ? 'opened' : opening ? 'opening' : preparing ? 'file_preparing' : 'loading'),
  );
  // Comics: number of pages, and first and last pages on screen.
  let pageCount = $state(0);
  let page = $state(0);
  let lastPage = $state(0);
  let startPage = $state(0);
  let comic = $state<ComicPages>();
  /** Why no page of the comic is on screen. */
  let pageError = $state('');
  let openedPage: number | null = null;
  /** Where the pages of the PDF are. */
  let pdfPlace: Place | null = null;
  let settings = $state<ReaderSettings>({ double_page: false, rtl: null });
  /** Those that the server has could not be read: what was changed since, which is all we know. */
  let unread: Partial<ReaderSettings> | null = null;
  /** Of the document. */
  let type = $state<DocumentType>();
  /** The EPUB says in which direction it is read. */
  let isDirected = $state(false);
  /** Comics only differ by the direction in which they are read. */
  const hasDirection = $derived(
    kind === 'comic' ||
      (isComic(type ?? '') && (kind === 'pdf' || (kind === 'epub' && ready && !isDirected))),
  );
  const rtl = $derived(settings.rtl ?? type === 'manga');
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
  /** The note being typed, which is only sent once it is left. */
  let typed = $state.raw<{ of: Annotation; note: string } | null>(null);
  const isTyped = $derived(typed !== null && typed.note !== (typed.of.note ?? ''));
  holdPage(() => (isTyped || drafts.size > 0 || unkept !== null) && 'changes');
  onDestroy(() => {
    if (typed && isTyped) void saveNote(typed.of, typed.note);
    // Those that could not be saved are sent once more, and told if they still cannot be.
    for (const [id, { note, error }] of [...drafts]) {
      const of = annotations.find((a) => a.id === id);
      if (of && error) void saveNote(of, note);
    }
  });
  interface Passage {
    location: Place;
    excerpt: string;
  }
  /** Passages that could not be highlighted, and why. */
  let unkept = $state.raw<{ passages: Passage[]; why: string } | null>(null);
  /** Why the place is not saved. */
  let unplaced = $state('');
  /** A highlight with a note, whose deletion was asked for. */
  let removing = $state.raw<Annotation | null>(null);
  let gone = false;
  onDestroy(() => {
    gone = true;
    // Once more, then told.
    if (unkept) void keep();
  });

  let epub: EpubView | null = null;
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
    const themes = epub?.rendition?.themes;
    if (!themes) return;
    const [ink, bg, accent] = ['--ink', '--surface', '--accent'].map(color);
    try {
      themes.register('rayonne', {
        body: { color: `${ink} !important`, background: `${bg} !important` },
        a: { color: `${accent} !important` },
      });
      themes.select('rayonne');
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
  let saves = 0;

  /** `atEnd` tells that the user turned the pages up to the end. */
  function savePos(pos: unknown, atEnd: boolean): void {
    if (looking) return;
    unsaved = pos;
    finished ||= atEnd;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(flushPos, 800);
  }

  /** Saves the position now, for instance before the page is closed. */
  async function flushPos(): Promise<void> {
    clearTimeout(saveTimer);
    if (unsaved === null) return;
    const [pos, atEnd, mine] = [unsaved, finished, ++saves];
    unsaved = null;
    finished = false;
    try {
      await hidden.first(api.putPosition(bookId, format.toUpperCase(), pos, atEnd));
      if (mine === saves) unplaced = '';
    } catch (e) {
      finished ||= atEnd;
      // Another place was sent since.
      if (mine !== saves) return;
      // It is sent again with the next page, or when the reader is closed.
      unsaved ??= pos;
      unplaced = $explain(e);
      if (gone && !hidden.covered)
        notices.add({ text: `${$t('place_not_saved')} ${unplaced}`, error: true });
    }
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
    showHighlights();
  }

  /** What did not come. Someone may have replaced the file since the book was opened. */
  function tellCut(why: unknown, again: () => void, text = ''): void {
    const isOther = why instanceof ApiError && why.status === 412;
    cut = {
      text: isOther ? $t('pdf_interrupted') : `${text} ${$explain(why)}`.trim(),
      again: isOther ? () => attempt++ : again,
    };
  }

  async function openEpub(
    el: HTMLElement,
    { book, files }: { book: Book; files: EpubFiles },
    saved: Place | null,
  ): Promise<void> {
    const events: EpubEvents = {
      renewed: applyEpubTheme,
      // Shows the highlighted passages again in each section.
      rendered: () => {
        // Screen readers say it before the text.
        for (const frame of el.querySelectorAll('iframe')) frame.title = $t('document_text');
        applyEpubTheme();
        showHighlights();
      },
      moved: (cfi, atEnd) => savePos({ cfi }, atEnd),
      turning: () => (looking = false),
      // The text has its own window, that the page does not hear.
      key: (e) => {
        hidden.onKey(e);
        onKeydown(e);
      },
      selected: (selected) => (canHighlight = selected),
      followed: (place) => void follow(place),
      failed: (why, again) => tellCut(why, again),
      completed: (why) => {
        if (why === undefined) cut = null;
        else tellCut(why, () => void epub?.again(), $t('images_missing'));
      },
    };
    const view = new EpubView(
      book,
      el,
      settings.double_page,
      events,
      files,
      isComic(type ?? '') && rtl,
    );
    epub = view;
    await view.open();
    const found = passage ? await findPassage(book, passage).catch(() => null) : null;
    if (epub !== view) return;
    const lost = files.takeError();
    // It would open elsewhere, without a word.
    if (lost !== undefined) throw lost;
    // When the user or the system changes the theme.
    unsubTheme = shownTheme.subscribe(applyEpubTheme);
    // Nothing is saved before the place is known.
    looking = true;
    const places = [found, saved?.cfi].filter((place) => typeof place === 'string');
    const shown = await view.start(places);
    if (epub !== view) return;
    isDirected = view.hasDirection;
    ready = true;
    // The file can have been replaced since, or be slow. The place is then kept until pages
    // are turned, and can be asked for again.
    looking = !shown || (places.length > 0 && shown.place !== saved?.cfi);
    before = looking ? saved : null;
    if (!looking && view.place) savePos({ cfi: view.place }, view.isWhole);
    if (found && shown?.place === found) markPassage(found);
    showHighlights();
  }

  function showHighlights(): void {
    epub?.highlight(annotations.flatMap((a) => a.location?.cfi ?? []));
  }

  /** Goes to a place of the EPUB, or tells that it cannot. `again` is for after a cut. */
  async function goToCfi(cfi: string, again: () => void): Promise<'shown' | 'lost' | 'left'> {
    error = '';
    cut = null;
    try {
      const end = (await epub?.go(cfi)) ?? 'left';
      if (end === 'lost') error = $t('place_lost');
      return end;
    } catch (e) {
      tellCut(e, again);
      return 'lost';
    }
  }

  /** Keeps the place where the reader is, before another one is looked at. */
  function look(from: Place | null): void {
    if (from && !(looking && before)) before = from;
    looking = true;
  }

  /** Follows a link of the EPUB, and keeps the place where it was. */
  async function follow(place: string | null): Promise<void> {
    if (place === null) {
      error = $t('place_lost');
      return;
    }
    const former = { looking, before };
    look(epub?.place ? { cfi: epub.place } : null);
    if ((await goToCfi(place, () => void follow(place))) === 'lost') ({ looking, before } = former);
  }

  /** Address of a passage, for epub.js. */
  async function findPassage(open: Book, p: Destination): Promise<string | null> {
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
    epub?.rendition?.annotations.add('underline', cfi, {}, undefined, 'rayonne-found', {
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
    if (kind === 'epub') {
      const again = () => void resume();
      if (!before?.cfi || (await goToCfi(before.cfi, again)) !== 'shown') return;
    }
    looking = false;
    if (kind === 'epub' && epub?.place) savePos({ cfi: epub.place }, epub.isWhole);
    if (kind === 'pdf') showPdf(before);
    else if (kind === 'comic') void comic?.show(before?.page ?? 0);
    before = null;
  }

  function reload(): void {
    void flushPos();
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

  function onPdfTurn(at: PdfLocation, count: number, moved: boolean, read: boolean): void {
    page = at.page;
    pdfPlace = { ...at };
    pageCount = count;
    if (moved) looking = false;
    savePos(at, read);
  }

  /** Highlights what is selected. */
  function highlight(): void {
    if (kind === 'epub') {
      const taken = epub?.takeSelection();
      if (taken) void keep([{ location: { cfi: taken.cfi }, excerpt: taken.excerpt }]);
    } else {
      void keep(pdf?.takeSelection() ?? []);
    }
  }

  function takeUnkept(): Passage[] {
    const taken = unkept?.passages ?? [];
    unkept = null;
    return taken;
  }

  /** Saves passages, then those that could not be before. */
  async function keep(passages: Passage[] = []): Promise<void> {
    const all = [...passages, ...takeUnkept()];
    for (const [i, { location, excerpt }] of all.entries()) {
      try {
        await annotate(location, excerpt, 'yellow');
      } catch (e) {
        const [left, why] = [all.slice(i), $explain(e)];
        if (gone) {
          const lost = left.map((passage) => `«\u00a0${passage.excerpt}\u00a0»`).join(' ');
          notices.add({ text: `${$t('highlight_not_saved')} ${why} ${lost}`, error: true });
        } else {
          unkept = { passages: [...left, ...takeUnkept()], why };
        }
        break;
      }
    }
    showHighlights();
  }

  async function annotate(location: Place, excerpt: string | null, color: string): Promise<void> {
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
  }

  async function bookmarkPage(): Promise<void> {
    error = '';
    try {
      await annotate({ page }, null, 'blue');
    } catch (e) {
      error = $explain(e);
      if (gone) notices.add({ text: `${$t('note_not_saved')} ${error}`, error: true });
    }
  }

  function goTo(a: Annotation): void {
    if (kind === 'epub' && a.location?.cfi) {
      void follow(a.location.cfi);
    } else if (kind === 'comic' && typeof a.location?.page === 'number') {
      // Nothing was turned before the first page is on screen.
      look({ page: ready ? page : startPage });
      openedPage = null;
      void comic?.show(a.location.page);
    } else if (kind === 'pdf' && a.location?.page) {
      look(pdfPlace);
      showPdf(a.location);
    }
  }

  function askToRemove(a: Annotation): void {
    if (drafts.get(a.id)?.note || a.note) removing = a;
    else void removeAnnotation(a);
  }

  async function removeAnnotation(a: Annotation): Promise<void> {
    try {
      await api.deleteAnnotation(a.id);
      annotations = annotations.filter((x) => x.id !== a.id);
      // Its note goes with it.
      drafts.delete(a.id);
      if (typed?.of.id === a.id) typed = null;
      showHighlights();
    } catch (e) {
      error = $explain(e);
    }
  }

  async function saveNote(a: Annotation, note: string): Promise<void> {
    if (typed?.of.id === a.id) typed = null;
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
    // The one that was just typed may still be on its way. Otherwise the note stays as it is on
    // the server: it can have been changed on another device.
    const draft = drafts.get(a.id);
    try {
      await api.updateAnnotation(a.id, { ...(draft && { note: draft.note }), shared });
      a.shared = shared;
      if (draft) a.note = draft.note;
      if (draft && drafts.get(a.id) === draft) drafts.delete(a.id);
    } catch (e) {
      box.checked = !shared;
      error = $explain(e);
    }
  }

  $effect(() => {
    void attempt;
    let cancelled = false;
    const leaving = new AbortController();
    const fmt = format.toUpperCase();
    const path = `/books/${bookId}/formats/${fmt}/read`;
    const onReceived = (now: Received): void => {
      if (!cancelled) received = now;
    };
    const opened = readerOf(fmt) ?? 'other';
    /** The server may still be making what it sends for a file for Kindle. */
    const openWhenMade = async (): Promise<PartialFile> => {
      for (;;) {
        try {
          return await openPartially(path, leaving.signal, onReceived);
        } catch (e) {
          if (cancelled || !(e instanceof ApiError) || e.code !== 'reading_waiting') throw e;
          preparing = true;
          await new Promise((resolve) => setTimeout(resolve, MADE_AGAIN));
          if (cancelled) throw e;
        }
      }
    };
    kind = opened;
    error = '';
    ready = opening = canRetry = preparing = false;
    pageError = '';
    received = cut = null;

    (async () => {
      if (opened === 'other') return;
      try {
        const [content, saved, kept] = await Promise.all([
          opened === 'comic' ? api.comicPages(bookId, fmt) : openWhenMade(),
          // Without it, the book would open at its start, and the place would be lost.
          api.getPosition(bookId, fmt).then((r) => r.position),
          api
            .readerSettings(bookId)
            .then(({ settings, type }) => ({ settings, type }))
            .catch(() => null),
        ]);
        if (cancelled) return;
        received = null;
        preparing = false;
        opening = opened === 'epub';
        settings = kept?.settings ?? { double_page: opened === 'epub', rtl: null };
        type = kept?.type;
        unread = kept ? null : {};
        await loadAnnotations(fmt);
        if (cancelled) return;
        if ('read' in content && opened === 'epub') {
          const el = await waitContainer();
          const found = await openBook(content, () => download(path, leaving.signal, onReceived));
          if (cancelled) {
            found.files.close();
            return;
          }
          received = null;
          await openEpub(el, found, saved);
        } else if ('read' in content) {
          openPdf(content, saved);
        } else {
          const wanted = passage?.location.page;
          if (wanted) {
            looking = true;
            before = saved;
          }
          startPage = Math.min(wanted ? wanted - 1 : (saved?.page ?? 0), content.pages - 1);
          // Also before it is there.
          page = lastPage = startPage;
          pageCount = content.pages;
        }
      } catch (e) {
        if (cancelled) return;
        preparing = false;
        error = $explain(e);
        // A refusal would be the same again.
        canRetry = !isFinal(e);
        leaving.abort();
      }
    })();

    return () => {
      cancelled = true;
      leaving.abort();
      unsubTheme?.();
      unsubTheme = undefined;
      epub?.close();
      epub = null;
    };
  });

  function turnPage(forward: boolean): void {
    if (kind === 'epub') {
      epub?.turn(forward);
      return;
    }
    looking = false;
    if (kind === 'comic') void (forward ? comic?.next() : comic?.previous());
    else if (kind === 'pdf') (forward ? pdf?.next : pdf?.previous)?.();
  }

  function onKeydown(e: KeyboardEvent): void {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if (e.defaultPrevented || dialogs.any) return;
    const { target } = e;
    if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement) return;
    const isRtl = kind === 'epub' ? epub?.isRtl === true : hasDirection && rtl;
    turnPage((e.key === 'ArrowRight') !== isRtl);
  }

  function changeSettings(change: Partial<ReaderSettings>): void {
    settings = { ...settings, ...change };
    showSettings();
    void keepSettings(change).catch(() => {});
  }

  function showSettings(): void {
    epub?.setDouble(settings.double_page);
    epub?.setRtl(isComic(type ?? '') && rtl);
  }

  /** The server takes them all at once: those that could not be read are asked for first. */
  async function keepSettings(change: Partial<ReaderSettings>): Promise<void> {
    if (unread) {
      unread = { ...unread, ...change };
      const { settings: kept, type: now } = await api.readerSettings(bookId);
      // Another change was faster.
      if (!unread) return;
      settings = { ...settings, ...kept, ...unread };
      unread = null;
      type = now;
      showSettings();
    }
    await api.saveReaderSettings(bookId, settings);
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
  {#snippet highlightButton()}
    <!-- Pressing the button must not drop the selection. -->
    <button disabled={!canHighlight} onpointerdown={(e) => e.preventDefault()} onclick={highlight}>
      {@render label('✎', $t('highlight'))}
    </button>
  {/snippet}

  <div class="reader__bar">
    <button onclick={onBack}>{@render label('←', $t('back'), true)}</button>
    {#if kind === 'epub'}
      <button onclick={() => turnPage(false)} disabled={!ready}>
        {@render label('‹', $t('prev'))}
      </button>
      <button onclick={() => turnPage(true)} disabled={!ready}>
        {@render label('›', $t('next'))}
      </button>
      {#if before?.cfi}
        <button onclick={resume}>{@render label('↩', $t('resume_reading'))}</button>
      {/if}
      {@render highlightButton()}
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
      {@render highlightButton()}
      {#if before}
        <button onclick={resume}>{@render label('↩', $t('resume_reading'))}</button>
      {/if}
    {/if}
    {#if kind === 'epub' || (kind !== 'other' && pageCount)}
      <span class="spacer"></span>
      <button
        class={settings.double_page ? 'active' : ''}
        aria-pressed={settings.double_page}
        disabled={kind === 'epub' && !ready}
        onclick={() => changeSettings({ double_page: !settings.double_page })}
      >
        {@render label('◫', $t('double_page'))}
      </button>
      {#if hasDirection}
        {const way = $derived($t(rtl ? 'reading_rtl' : 'reading_ltr'))}
        <button aria-label={way} title={way} onclick={() => changeSettings({ rtl: !rtl })}>
          {@render label(rtl ? '←' : '→', $t('reading_direction'), true)}
        </button>
      {/if}
      <button
        class={showPanel ? 'active' : ''}
        aria-expanded={showPanel}
        onclick={() => (showPanel = !showPanel)}
      >
        {@render label('☰', $t('annotations'))} ({annotations.length})
      </button>
    {/if}
  </div>

  {#if error}
    <p class="error" role="alert">
      {error}
      {#if canRetry}<button onclick={() => attempt++}>{$t('part_retry')}</button>{/if}
    </p>
  {/if}
  {#if cut}
    <p class="error" role="alert">
      {cut.text}
      <button
        onclick={() => {
          const again = cut?.again;
          cut = null;
          again?.();
        }}
      >
        {$t('part_retry')}
      </button>
    </p>
  {/if}
  {#if unplaced}
    <p class="error" role="alert">
      {$t('place_not_saved')}
      {unplaced}
      <button onclick={flushPos}>{$t('part_retry')}</button>
    </p>
  {/if}
  {#if unkept}
    <p class="error" role="alert">
      {$t('highlight_not_saved')}
      {unkept.why}
      <button onclick={() => keep()}>{$t('part_retry')}</button>
      <button onclick={() => (unkept = null)}>{$t('cancel')}</button>
    </p>
  {/if}
  {#if unknown}
    <p class="error" role="alert">
      {$t('annotations_missing')}
      {unknown}
      <button onclick={retryAnnotations}>{$t('part_retry')}</button>
    </p>
  {/if}

  <div class="reader__body">
    <div class="reader__main">
      {#if kind === 'epub' || kind === 'comic'}
        <!-- The figures are not read aloud each time that they change. -->
        <p class="spoken" role="status">{ready || !(error || pageError) ? stage : ''}</p>
        {#if !ready && !error && !(kind === 'comic' && pageCount)}<Waiting
            text={stage}
            {received}
          />{/if}
      {/if}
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
              rtl={hasDirection && rtl}
              highlights={[...annotations, ...sharedByOthers].map(({ id, location }) => ({
                id,
                location,
              }))}
              onTurn={onPdfTurn}
              onFollow={() => look(pdfPlace)}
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
            {rtl}
            bind:error={pageError}
            onTurn={(from, to, isShown) => {
              ready ||= isShown;
              // Also when the page itself is touched to turn it.
              if (openedPage === null) openedPage = from;
              else if (from !== openedPage) looking = false;
              page = from;
              lastPage = to;
              // All the pages can be on screen at once, once they came.
              const turned = page !== startPage || (page === 0 && ready);
              savePos({ page }, isShown && turned && lastPage >= pageCount - 1);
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
                  oninput={(e) => (typed = { of: a, note: e.currentTarget.value })}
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
                <button class="ghost" onclick={() => askToRemove(a)}>{$t('delete')}</button>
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

{#if removing}
  <Question
    title={$t('annotation_delete')}
    action={$t('delete')}
    onYes={() => removing && void removeAnnotation(removing)}
    onClose={() => (removing = null)}
  >
    {$t('annotation_delete_hint')} «&nbsp;{drafts.get(removing.id)?.note ?? removing.note}&nbsp;»
  </Question>
{/if}

<style>
  /* The passages are drawn over the frame of the EPUB, not in it. */
  .reader__epub :global(.rayonne-hl) {
    fill: var(--highlight);
    fill-opacity: 0.35;
  }
  .spoken {
    position: absolute;
    width: 1px;
    height: 1px;
    margin: 0;
    overflow: hidden;
    clip-path: inset(50%);
  }
</style>
