<script lang="ts" module>
  import type { Place } from '../lib/api';

  /** Where something is in a PDF. Pages are counted from 1. */
  export interface PdfLocation extends Place {
    page: number;
  }
  export interface PdfHighlight {
    id: string;
    location: Place;
  }
</script>

<script lang="ts">
  // This component is only loaded when a PDF is opened: PDF.js is large.
  import { onDestroy, onMount } from 'svelte';
  import {
    AnnotationMode,
    getDocument,
    GlobalWorkerOptions,
    InvalidPDFException,
    PasswordResponses,
    PDFDataRangeTransport,
    type PDFDocumentLoadingTask,
    type PDFDocumentProxy,
  } from 'pdfjs-dist/legacy/build/pdf.mjs';
  import rendererUrl from 'pdfjs-dist/legacy/build/pdf.renderer.min.mjs?url';
  import workerUrl from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs?url';
  import {
    EventBus,
    LinkTarget,
    PDFLinkService,
    PDFViewer,
    SpreadMode,
  } from 'pdfjs-dist/legacy/web/pdf_viewer.mjs';
  import 'pdfjs-dist/legacy/web/pdf_viewer.css';
  import { t } from '../lib/i18n';
  import type { PartialFile } from '../lib/remote';
  import { visibleTextRange } from '../lib/search';
  import PartMissing from './PartMissing.svelte';

  let {
    file,
    start,
    found,
    double,
    rtl = false,
    highlights,
    onTurn,
    onFollow,
    onSelect,
    onReload,
  }: {
    file: PartialFile;
    start: PdfLocation | null;
    /** Text to mark on the first page shown, without its spaces. */
    found?: string;
    double: boolean;
    /** Of two pages side by side, the first one is on the right. */
    rtl?: boolean;
    highlights: PdfHighlight[];
    /** `moved` tells whether the user left the page shown first, `read` whether they saw the end. */
    onTurn: (at: PdfLocation, count: number, moved: boolean, read: boolean) => void;
    /** A link of the PDF leads elsewhere in it. */
    onFollow: () => void;
    /** Tells whether there is a selection that can be highlighted. */
    onSelect: (selected: boolean) => void;
    /** Loads the page again, and comes back here. */
    onReload: () => void;
  } = $props();

  GlobalWorkerOptions.workerSrc = workerUrl;
  GlobalWorkerOptions.rendererSrc = rendererUrl;

  /** Reads only the parts of the file that the pages shown need. */
  class Transport extends PDFDataRangeTransport {
    file: PartialFile;
    constructor(file: PartialFile) {
      super(file.size, null);
      this.file = file;
    }
    override requestDataRange(begin: number, end: number): void {
      this.file.read(begin, end).then(
        (data) => this.onDataRange(begin, new Uint8Array(data)),
        () => {
          // PDF.js would wait for ever.
          if (!task?.destroyed) isCut = true;
        },
      );
    }
  }

  /** Why the program that reads the PDF, or one of its files, did not load. */
  let missing = $state.raw<{ error: unknown; text: string } | null>(null);

  /** Loads what some pages need: fonts, character maps and image decoders. */
  class Extras {
    urls: Record<string, string>;
    constructor(urls: Record<string, string>) {
      this.urls = urls;
    }
    async fetch({ kind, filename }: { kind: string; filename: string }): Promise<Uint8Array> {
      try {
        const answer = await fetch(`${this.urls[kind]}${filename}`);
        if (!answer.ok) throw new Error(`${filename}: ${answer.status}`);
        return new Uint8Array(await answer.arrayBuffer());
      } catch (error) {
        // The pages are still shown, as well as they can be.
        if (!task?.destroyed) missing ??= { error, text: $t('pdf_incomplete') };
        throw error;
      }
    }
  }

  let container = $state<HTMLDivElement>();
  let error = $state('');
  /** A part of the file did not come. */
  let isCut = $state(false);
  let ready = $state(false);
  let givePassword = $state<((password: string) => void) | null>(null);
  let wrongPassword = $state(false);
  let password = $state('');

  let viewer: PDFViewer | undefined;
  let task: PDFDocumentLoadingTask | undefined;
  let resizing: ResizeObserver | undefined;
  /** Last text selected: pressing a button can drop the selection. */
  let selection: Range | null = null;
  let forget: ReturnType<typeof setTimeout> | undefined;
  /** Page shown before the user did anything. */
  let firstPage = 0;
  let wasAtEnd = false;
  let touched = false;
  let foundShown = false;

  onMount(() => {
    const eventBus = new EventBus();
    const linkService = new PDFLinkService({
      eventBus,
      externalLinkTarget: LinkTarget.BLANK,
    });
    viewer = new PDFViewer({
      container: container!,
      eventBus,
      linkService,
      removePageBorders: true,
      // Links work; forms are shown but cannot be filled in.
      annotationMode: AnnotationMode.ENABLE,
    });
    linkService.setViewer(viewer);
    const lead = linkService.goToDestination.bind(linkService);
    linkService.goToDestination = (to) => {
      onFollow();
      touched = false;
      return lead(to);
    };

    eventBus.on('pagesinit', () => {
      viewer!.currentScaleValue = 'auto';
      viewer!.spreadMode = double ? SpreadMode.EVEN : SpreadMode.NONE;
      if (start) show(start);
      ready = true;
    });
    eventBus.on(
      'updateviewarea',
      ({ location }: { location?: { pageNumber: number; top: number } }) => {
        if (ready && location) {
          const page = location.pageNumber;
          const { scrollHeight, scrollTop, clientHeight } = container!;
          const atEnd = scrollHeight - scrollTop - clientHeight < 5;
          if (!touched) [firstPage, wasAtEnd] = [page, atEnd];
          const moved = page !== firstPage;
          // The last page can be the first one too, or all can be on screen.
          const read = atEnd && (moved || !wasAtEnd || scrollHeight - clientHeight < 5);
          onTurn({ page, top: location.top }, viewer!.pagesCount, moved, read);
        }
      },
    );
    eventBus.on('pagerendered', ({ pageNumber }: { pageNumber: number }) => draw(pageNumber));
    eventBus.on('textlayerrendered', ({ pageNumber }: { pageNumber: number }) => {
      if (found && pageNumber === start?.page) markFound(pageNumber);
    });

    task = getDocument({
      range: new Transport(file),
      disableAutoFetch: true,
      disableStream: true,
      cMapUrl: '/pdfjs/cmaps/',
      iccUrl: '/pdfjs/iccs/',
      standardFontDataUrl: '/pdfjs/standard_fonts/',
      wasmUrl: '/pdfjs/wasm/',
      useWorkerFetch: false,
      BinaryDataFactory: Extras,
    });
    task.onPassword = (answer: (password: string) => void, reason: number) => {
      wrongPassword = reason === PasswordResponses.INCORRECT_PASSWORD;
      password = '';
      givePassword = answer;
    };
    task.promise.then(
      (pdf) => {
        linkService.setDocument(pdf);
        viewer!.setDocument(pdf);
      },
      (reason) => {
        if (task?.destroyed) return;
        console.error('The PDF did not open:', reason);
        if (reason instanceof InvalidPDFException) error = $t('pdf_unreadable');
        else missing = { error: reason, text: $t('pdf_reader_missing') };
      },
    );

    resizing = new ResizeObserver(() => {
      // Fits the pages again, unless the user chose a size.
      if (viewer?.pagesCount && viewer.currentScaleValue === 'auto') {
        viewer.currentScaleValue = 'auto';
      }
    });
    resizing.observe(container!);
    document.addEventListener('selectionchange', readSelection);
  });

  onDestroy(() => {
    document.removeEventListener('selectionchange', readSelection);
    clearTimeout(forget);
    resizing?.disconnect();
    // It accepts nothing, whatever its types say.
    viewer?.setDocument(null as unknown as PDFDocumentProxy);
    viewer?.cleanup();
    void task?.destroy();
  });

  export function show(at: PdfLocation): void {
    touched = false;
    const [rect] = at.rects ?? [];
    const view = viewer?.getPageView(at.page - 1);
    if (!view) return;
    let top = at.top ?? null;
    // A little above the highlight.
    if (rect)
      top = view.viewport.convertToPdfPoint(
        0,
        Math.max(0, rect[1] - 0.05) * view.viewport.height,
      )[1];
    const destArray = top === null ? null : [null, { name: 'XYZ' }, null, top, null];
    viewer!.scrollPageIntoView({
      pageNumber: at.page,
      destArray: destArray as unknown as never[],
      allowNegativeOffset: true,
    });
  }

  export function next(): void {
    touched = true;
    viewer?.nextPage();
  }
  export function previous(): void {
    touched = true;
    viewer?.previousPage();
  }
  export function zoom(larger: boolean): void {
    if (larger) viewer?.increaseScale();
    else viewer?.decreaseScale();
  }

  $effect(() => {
    const mode = double ? SpreadMode.EVEN : SpreadMode.NONE;
    if (ready && viewer!.spreadMode !== mode) {
      viewer!.spreadMode = mode;
      viewer!.currentScaleValue = 'auto';
    }
  });

  // ----- Highlights -----

  function pageElement(page: number): HTMLElement | null {
    return container?.querySelector(`.page[data-page-number="${page}"]`) ?? null;
  }

  /** Lines covered by a range, as parts of the page. */
  function rectsOf(range: Range, page: HTMLElement): [number, number, number, number][] {
    const box = page.getBoundingClientRect();
    const lines: DOMRect[] = [];
    for (const rect of range.getClientRects()) {
      if (rect.width < 1 || rect.height < 1) continue;
      // PDFs draw a line in many pieces.
      const last = lines.at(-1);
      const near = Math.abs(rect.left - (last?.right ?? 0)) < rect.height;
      if (last && near && Math.abs(rect.top - last.top) < rect.height / 2) {
        const top = Math.min(last.top, rect.top);
        const bottom = Math.max(last.bottom, rect.bottom);
        const right = Math.max(last.right, rect.right);
        lines[lines.length - 1] = new DOMRect(last.left, top, right - last.left, bottom - top);
      } else {
        lines.push(rect);
      }
    }
    const part = (value: number) => Math.round(value * 1e4) / 1e4;
    return lines.map((r) => [
      part((r.left - box.left) / box.width),
      part((r.top - box.top) / box.height),
      part(r.width / box.width),
      part(r.height / box.height),
    ]);
  }

  /** On a page: the browser would stop with those that a program can write. */
  const MAX_MARKS = 5000;

  function addLayer(page: HTMLElement, name: string, rects: number[][]): void {
    page.querySelector(`.${name}`)?.remove();
    if (!rects.length) return;
    const layer = document.createElement('div');
    layer.className = `marks ${name}`;
    for (const rect of rects) {
      if (!Array.isArray(rect)) continue;
      const mark = document.createElement('div');
      const [left, top, width, height] = rect.map((x) => `${x * 100}%`);
      Object.assign(mark.style, { left, top, width, height });
      layer.append(mark);
    }
    page.append(layer);
  }

  function draw(number: number): void {
    const page = pageElement(number);
    // Pages far from the screen are empty and drawn later.
    if (!page?.querySelector('canvas')) return;
    const here = highlights.filter((h) => h.location?.page === number);
    addLayer(
      page,
      'highlights',
      // What programs wrote may not be right.
      here
        .flatMap(({ location: { rects } }) => (Array.isArray(rects) ? rects : []))
        .slice(0, MAX_MARKS),
    );
  }

  $effect(() => {
    void highlights;
    if (ready) for (let page = 1; page <= viewer!.pagesCount; page += 1) draw(page);
  });

  function markFound(number: number): void {
    const page = pageElement(number);
    const text = page?.querySelector('.textLayer');
    if (!page || !text || !found) return;
    // Words cut at the end of a line are not the same in the PDF: look for a
    // half if the whole is not there.
    const half = Math.floor(found.length / 2);
    for (const part of [found, found.slice(0, half), found.slice(half)]) {
      const range = part.length > 10 && visibleTextRange(text, part);
      if (range) {
        const rects = rectsOf(range, page);
        addLayer(page, 'found', rects);
        // Once only: the page is drawn again when its size changes.
        if (!foundShown && !touched) show({ page: number, rects });
        foundShown = true;
        return;
      }
    }
  }

  function readSelection(): void {
    const current = document.getSelection();
    const range = current?.rangeCount ? current.getRangeAt(0) : null;
    const inside = range && !range.collapsed && container?.contains(range.commonAncestorContainer);
    clearTimeout(forget);
    if (inside) {
      selection = range.cloneRange();
      onSelect(true);
    } else {
      // Not at once: on a phone, touching the button drops the selection first.
      forget = setTimeout(() => {
        selection = null;
        onSelect(false);
      }, 400);
    }
  }

  /** What is selected: one highlight per page. */
  export function takeSelection(): { location: PdfLocation; excerpt: string }[] {
    const taken: { location: PdfLocation; excerpt: string }[] = [];
    if (!selection) return taken;
    for (const text of container!.querySelectorAll('.textLayer')) {
      if (!selection.intersectsNode(text)) continue;
      const range = document.createRange();
      range.selectNodeContents(text);
      if (range.compareBoundaryPoints(Range.START_TO_START, selection) < 0) {
        range.setStart(selection.startContainer, selection.startOffset);
      }
      if (range.compareBoundaryPoints(Range.END_TO_END, selection) > 0) {
        range.setEnd(selection.endContainer, selection.endOffset);
      }
      const page = text.closest<HTMLElement>('.page')!;
      const rects = rectsOf(range, page);
      // Lines are separate elements, without a space between them.
      const holder = document.createElement('div');
      holder.append(range.cloneContents());
      holder.querySelectorAll('br').forEach((br) => br.replaceWith(' '));
      const excerpt = (holder.textContent ?? '').replace(/\s+/g, ' ').trim();
      if (rects.length && excerpt) {
        taken.push({ location: { page: Number(page.dataset.pageNumber), rects }, excerpt });
      }
    }
    document.getSelection()?.removeAllRanges();
    return taken;
  }

  function unlock(e: Event): void {
    e.preventDefault();
    const answer = givePassword;
    givePassword = null;
    answer?.(password);
  }
</script>

{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if isCut}
  <p class="error" role="alert">
    {$t('pdf_interrupted')}
    <button type="button" onclick={onReload}>{$t('part_retry')}</button>
  </p>
{/if}
{#if missing}<PartMissing {...missing} {onReload} />{/if}
{#if givePassword}
  <form onsubmit={unlock}>
    <label>
      {wrongPassword ? $t('pdf_wrong_password') : $t('pdf_password')}
      <input type="password" bind:value={password} autocomplete="off" />
    </label>
    <button type="submit" class="primary">{$t('open')}</button>
  </form>
{:else if !ready && !error && !isCut}
  <p class="muted">{$t('loading')}</p>
{/if}

<div class="frame">
  <!-- PDF.js needs a scrolling element with an absolute position. -->
  <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
  <div
    class={['scroll', { rtl }]}
    bind:this={container}
    tabindex="0"
    role="document"
    onwheel={() => (touched = true)}
    onpointerdown={() => (touched = true)}
    onkeydown={() => (touched = true)}
  >
    <div class="pdfViewer"></div>
  </div>
</div>

<style>
  .frame {
    position: relative;
    flex: 1;
    min-height: 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .scroll {
    position: absolute;
    inset: 0;
    overflow: auto;
    background: var(--surface-2);
  }
  form {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--space-3);
    margin-bottom: var(--space-3);
  }
  .scroll :global(.marks) {
    position: absolute;
    inset: 0;
    pointer-events: none;
    mix-blend-mode: multiply;
  }
  .scroll :global(.marks div) {
    position: absolute;
    background: var(--highlight);
    opacity: 0.45;
  }
  .scroll :global(.found div) {
    background: var(--accent);
    opacity: 0.25;
  }
  .rtl :global(.spread) {
    direction: rtl;
  }
  .rtl :global(.page) {
    direction: ltr;
  }
</style>
