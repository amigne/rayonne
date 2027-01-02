import { EpubCFI, type Book, type Contents, type Location, type Rendition } from 'epubjs';
import type { default as Section, SpineItem } from 'epubjs/types/section';
import type { EpubFiles } from './epub-files';
import { inTime, Late } from './wait';

/** epub.js waits for ever for a place that the book does not have. */
const DISPLAY_MS = 10_000;
/** And for ever for some files that are damaged. */
const OPEN_MS = 60_000;
/** Between the moment when a page is shown and that when epub.js knows which one it is. */
const LOCATE_MS = 2_000;
/** Between two looks at what is selected. */
const SELECTION_MS = 200;
/** Looks without a selection before it is forgotten: on a phone, touching a button drops it. */
const FORGET_AFTER = 3;
/** Stands for the address of the book, to tell its own links from those to web sites. */
const INSIDE = 'http://book.invalid';

/** A section on screen. The types of epub.js leave most of it out. */
interface View {
  index: number;
  contents?: Contents;
  highlights: Record<string, unknown>;
  highlight(cfi: string, data: object, done: undefined, name: string): void;
  unhighlight(cfi: string): void;
}

const decoded = (text: string): string => {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
};

/** The section that holds a place, or -1. */
function sectionOf(cfi: string): number {
  try {
    return new EpubCFI(cfi).spinePos;
  } catch {
    return -1;
  }
}

/** Waits until epub.js knows which page it shows. It says nothing if it is still the same. */
async function located(on: Rendition): Promise<void> {
  const known = new Promise<void>((resolve) => on.once('relocated', () => resolve()));
  await inTime(known, LOCATE_MS).catch(() => {});
}

export interface EpubEvents {
  /** There is a new rendition, that knows nothing of the former one. */
  renewed: () => void;
  rendered: () => void;
  /** `atEnd` tells that pages were turned up to the end, or that all is on screen. */
  moved: (cfi: string, atEnd: boolean) => void;
  turning: () => void;
  /** A key was pressed in the text, which has its own window. */
  key: (e: KeyboardEvent) => void;
  /** Tells whether there is a selection that can be highlighted. */
  selected: (selected: boolean) => void;
  /** A link of the book was chosen. There is no place when the book does not show it. */
  followed: (place: string | null) => void;
  /** A section did not come: the page stays, and `again` asks for it once more. */
  failed: (why: unknown, again: () => void) => void;
  /** A section is shown. `why` tells why images of it did not come, if it is so. */
  completed: (why: unknown) => void;
}

interface Selected {
  contents: Contents;
  range: Range;
  excerpt: string;
}

/**
 * An EPUB on screen, and where it is. epub.js only keeps the former place until it has
 * shown another one, and comes back there when anything else is asked for meanwhile. So
 * what is asked for while it goes somewhere waits here.
 */
export class EpubView {
  rendition: Rendition | null = null;
  /** The last place that was shown. */
  place: string | undefined;
  /** The whole book is on screen. */
  isWhole = false;

  #book: Book;
  #el: HTMLElement;
  #events: EpubEvents;
  #files: EpubFiles | null;
  #failed: Promise<never>;
  #resizing: ResizeObserver;
  /** Each search of a place has a number: only the last one counts. */
  #last = 0;
  #isGoing = false;
  #isClosed = false;
  #hasTurned = false;
  /** Pages that are being turned. */
  #turning = 0;
  /** The page was only laid out again: the place is the same, until it is left. */
  #isSame = false;
  #size = '';
  /** Ends the search of a place when another one is asked for. */
  #leave: () => void = () => {};
  /** Pages were turned meanwhile, forward or not. */
  #turn: boolean | null = null;
  #double: boolean;
  /** From right to left, unless the book says otherwise. */
  #rtl: boolean;
  #shownDouble: boolean;
  #error: unknown;
  /** The last place was not found because its section did not come. */
  #isCut = false;
  /** Why a page could not be turned. */
  #cut: unknown;
  /** Someone was told that a section did not come. The page is laid out again around that. */
  #isTold = false;
  #watching: ReturnType<typeof setInterval>;
  #selected: Selected | null = null;
  #looksWithout = 0;

  constructor(
    book: Book,
    el: HTMLElement,
    double: boolean,
    events: EpubEvents,
    files: EpubFiles | null = null,
    rtl = false,
  ) {
    this.#rtl = rtl;
    this.#files = files;
    this.#book = book;
    this.#el = el;
    this.#events = events;
    this.#double = this.#shownDouble = double;
    this.#failed = new Promise((_, reject) => book.on('openFailed', reject));
    this.#failed.catch(() => {});
    this.#resizing = new ResizeObserver(() => this.#fit());
    this.#resizing.observe(el);
    // The pages are in a frame without scripts, whose events do not come in all browsers.
    this.#watching = setInterval(() => this.#watch(), SELECTION_MS);
  }

  #selection(): Selected | null {
    // It gives a list, whatever its type says.
    const shown = (this.rendition?.getContents() ?? []) as unknown as Contents[];
    for (const contents of shown) {
      const selection = contents.window?.getSelection();
      const range = selection?.rangeCount ? selection.getRangeAt(0) : null;
      const excerpt = selection?.toString().trim();
      if (range && !range.collapsed && excerpt) {
        return { contents, range: range.cloneRange(), excerpt };
      }
    }
    return null;
  }

  #watch(): void {
    const had = this.#selected !== null;
    const now = this.#selection();
    this.#looksWithout = now ? 0 : this.#looksWithout + 1;
    if (now || this.#looksWithout >= FORGET_AFTER) this.#selected = now;
    if (had !== (this.#selected !== null)) this.#events.selected(!had);
  }

  /** What is selected, which is then no longer. */
  takeSelection(): { cfi: string; excerpt: string } | null {
    const taken = this.#selection() ?? this.#selected;
    if (this.#selected) this.#events.selected(false);
    this.#selected = null;
    if (!taken) return null;
    const { contents, range, excerpt } = taken;
    const cfi = contents.cfiFromRange(range);
    contents.window?.getSelection()?.removeAllRanges();
    return { cfi, excerpt };
  }

  async open(): Promise<void> {
    // Not `ready`, which never comes when the table of contents is missing.
    await this.#wait(Promise.race([this.#book.opened, this.#failed]), OPEN_MS);
    // epub.js only has it with the table of contents, but always looks into it.
    (this.#book as { pageList?: unknown }).pageList ??= { pageFromCfi: () => -1, destroy() {} };
    const metadata = this.#metadata;
    // It can also say that it does not matter.
    if (!['ltr', 'rtl'].includes(metadata.direction ?? '')) metadata.direction = null;
    this.#joinNotes();
  }

  /** As `inTime`, but what is on its way may take longer: a slow connection is not a fault. */
  async #wait<T>(work: Promise<T>, ms: number): Promise<T> {
    for (;;) {
      try {
        return await inTime(work, ms);
      } catch (e) {
        if (!(e instanceof Late) || this.#isClosed || !this.#files?.isLoading) throw e;
      }
    }
  }

  /** epub.js knows no page around the sections that are outside the reading order. */
  #joinNotes(): void {
    const sections: Section[] = [];
    this.#book.spine.each((section: Section) => sections.push(section));
    sections.forEach((section, at) => {
      if (section.linear) return;
      const near = (some: Section[]) => some.find((other) => other.linear) as unknown as SpineItem;
      section.next = () => near(sections.slice(at + 1));
      section.prev = () => near(sections.slice(0, at).reverse());
    });
  }

  /** Highlights these passages, and no other. Those that the book does not have are left out. */
  highlight(cfis: string[]): void {
    const views = (this.rendition?.views() ?? []) as unknown as Pick<View[], 'forEach'>;
    views.forEach((view) => {
      if (!view.contents) return;
      const here = cfis.filter((cfi) => sectionOf(cfi) === view.index);
      for (const cfi of Object.keys(view.highlights)) {
        if (!here.includes(cfi)) view.unhighlight(cfi);
      }
      for (const cfi of here) {
        if (cfi in view.highlights) continue;
        try {
          // epub.js would fail each time that it lays the section out.
          const range = view.contents.range(cfi) as Range | null;
          if (range && !range.collapsed) view.highlight(cfi, {}, undefined, 'rayonne-hl');
        } catch {
          /* not a place of this book */
        }
      }
    });
  }

  /** epub.js only follows some links, and those to web sites are blocked in the frame. */
  #follow(click: Event, from: Section): void {
    const link = (click.target as Element | null)?.closest('a, area');
    const href = link?.getAttribute('href') ?? link?.getAttribute('xlink:href');
    if (!href || /^(mailto|tel):/i.test(href)) return;
    click.preventDefault();
    click.stopPropagation();
    let url: URL;
    try {
      url = new URL(href, INSIDE + from.url);
    } catch {
      this.#events.followed(null);
      return;
    }
    if (url.origin === INSIDE) {
      let place: string | null = null;
      this.#book.spine.each((section: Section) => {
        if (decoded(section.url ?? '') === decoded(url.pathname)) {
          place = section.href + decoded(url.hash);
        }
      });
      this.#events.followed(place);
    } else if (url.protocol === 'https:' || url.protocol === 'http:') {
      window.open(url.href, '_blank', 'noopener,noreferrer');
    }
  }

  /**
   * Shows the first of these places that the book has, or else its start. Gives that
   * place, or null if something else was asked for since.
   */
  async start(places: string[]): Promise<{ place?: string } | null> {
    for (const place of [...places, undefined]) {
      const end = await this.#show(place);
      if (end === 'left') return null;
      if (end === 'shown') return { place };
      // It would open elsewhere, and the place would be lost.
      if (this.#isCut) break;
    }
    throw this.#error;
  }

  /** Goes to a place, or comes back when the book does not have it. */
  async go(place: string): Promise<'shown' | 'lost' | 'left'> {
    const from = this.place;
    this.#turn = null;
    this.#isTold = false;
    const end = await this.#show(place);
    if (end !== 'lost') return end;
    this.#turn = null;
    const [why, isCut] = [this.#error, this.#isCut];
    const back = await this.#show(from);
    if (back === 'lost') throw this.#error;
    if (isCut && back === 'shown') {
      this.#isTold = true;
      throw why;
    }
    return back === 'shown' ? 'lost' : 'left';
  }

  get #metadata(): { direction?: string | null } {
    return (this.#book.packaging as unknown as { metadata?: object } | undefined)?.metadata ?? {};
  }

  /** The book says in which direction its pages go. */
  get hasDirection(): boolean {
    return !!this.#metadata.direction;
  }

  /** Its pages go from right to left. */
  get isRtl(): boolean {
    return this.hasDirection ? this.#metadata.direction === 'rtl' : this.#rtl;
  }

  /** For a book that says nothing of it. */
  setRtl(rtl: boolean): void {
    if (this.#rtl === rtl) return;
    this.#rtl = rtl;
    if (this.hasDirection || !this.place) return;
    this.#renew();
    void this.#show(this.place);
  }

  turn(forward: boolean): void {
    if (this.#isGoing) {
      this.#turn = forward;
      return;
    }
    this.#events.turning();
    void this.#turnPage(forward);
  }

  async #turnPage(forward: boolean): Promise<void> {
    const on = this.rendition;
    if (!on) return;
    this.#hasTurned = forward;
    this.#isSame = this.#isTold = false;
    this.#turning++;
    let why: unknown;
    try {
      await this.#wait(forward ? on.next() : on.prev(), DISPLAY_MS);
      why = this.#files?.takeError();
      if (why === undefined) await located(on);
    } catch {
      /* the page stays */
    }
    this.#turning--;
    why ??= this.#files?.takeError();
    if (why !== undefined) this.#cut = why;
    if (this.#turning) return;
    this.#hasTurned = false;
    if (this.#isClosed || this.#isGoing) return;
    if (this.#cut !== undefined) {
      const cut = this.#cut;
      this.#cut = undefined;
      // epub.js took the former page away before it had the new one.
      if ((await this.#show(this.place)) !== 'left') {
        this.#tell(cut, () => this.turn(forward));
      }
      return;
    }
    this.setDouble(this.#double);
    this.#fit();
  }

  #tell(why: unknown, again: () => void): void {
    this.#isTold = true;
    this.#events.failed(why, again);
  }

  /** Shows the page again, with the images that did not come. */
  async again(): Promise<void> {
    if (this.#isGoing || this.#turning || !this.rendition) return;
    this.#isTold = false;
    this.#clear();
    if ((await this.#show(this.place)) === 'lost') {
      this.#tell(this.#error, () => void this.again());
    }
  }

  /** As epub.js itself does when the direction changes. */
  #clear(): void {
    (this.rendition as (Rendition & { manager?: { clear(): void } }) | null)?.manager?.clear();
  }

  setDouble(double: boolean): void {
    this.#double = double;
    if (this.#isGoing || this.#turning || !this.rendition || !this.place) return;
    if (double === this.#shownDouble) return;
    this.#shownDouble = double;
    this.#isSame = true;
    this.rendition.spread(double ? 'auto' : 'none');
    this.#clear();
    void this.rendition.display(this.place);
  }

  close(): void {
    this.#isClosed = true;
    this.#resizing.disconnect();
    clearInterval(this.#watching);
    this.#leave();
    for (const item of [this.rendition, this.#book]) {
      try {
        item?.destroy();
      } catch {
        /* not opened yet */
      }
    }
    this.#files?.close();
  }

  async #show(place: string | undefined): Promise<'shown' | 'lost' | 'left'> {
    const mine = ++this.#last;
    const isLeft = (): boolean => this.#isClosed || mine !== this.#last;
    if (isLeft()) return 'left';
    this.#leave();
    const left = new Promise<void>((resolve) => (this.#leave = resolve));
    // One that looks for a place does nothing else until it finds it.
    const on = this.#isGoing || !this.rendition ? this.#renew() : this.rendition;
    this.#isGoing = true;
    this.#hasTurned = this.#isSame = this.#isCut = false;
    this.#files?.takeError();
    try {
      const failed = new Promise<never>((_, reject) => on.once('displayerror', reject));
      const shown = Promise.race([on.display(place), failed, left]);
      await this.#wait(shown, place ? DISPLAY_MS : OPEN_MS);
      if (isLeft()) return 'left';
      await located(on);
    } catch (e) {
      if (isLeft()) return 'left';
      const why = this.#files?.takeError();
      this.#isCut = why !== undefined;
      this.#error = why ?? e;
      return 'lost';
    }
    if (isLeft()) return 'left';
    this.#isGoing = false;
    this.setDouble(this.#double);
    this.#fit();
    const turn = this.#turn;
    this.#turn = null;
    // Once those who asked for this place know that it is there.
    if (turn !== null) setTimeout(() => this.#isClosed || this.turn(turn));
    return 'shown';
  }

  #renew(): Rendition {
    try {
      this.rendition?.destroy();
    } catch {
      /* not started yet */
    }
    this.#shownDouble = this.#double;
    // With its size in pixels, epub.js does not follow that of the window by itself.
    this.#size = `${this.#el.clientWidth} ${this.#el.clientHeight}`;
    const on = this.#book.renderTo(this.#el, {
      width: this.#el.clientWidth,
      height: this.#el.clientHeight,
      spread: this.#double ? 'auto' : 'none',
      defaultDirection: this.#rtl ? 'rtl' : 'ltr',
      resizeOnOrientationChange: false,
    });
    this.rendition = on;
    this.#events.renewed();
    on.on('relocated', (at: Location) => {
      const cfi = at?.start?.cfi;
      if (!cfi || this.rendition !== on) return;
      this.#files?.around(at.start.index);
      this.isWhole = at.atStart === true && at.atEnd === true;
      // The start of the page is a little before the place: it would go back each time.
      // epub.js can tell it several times.
      if (this.#isSame && this.place) return;
      this.place = cfi;
      this.#events.moved(cfi, this.isWhole || (this.#hasTurned && at.atEnd === true));
    });
    on.on('rendered', (section: Section, view?: View) => {
      const follow = (click: Event): void => this.#follow(click, section);
      view?.contents?.document.addEventListener('click', follow, true);
      this.#events.rendered();
      const why = this.#files?.missing.get(section.index);
      if (why !== undefined || !this.#isTold) this.#events.completed(why);
    });
    on.on('keydown', this.#events.key);
    return on;
  }

  #fit(): void {
    const { clientWidth: width, clientHeight: height } = this.#el;
    if (this.#isGoing || this.#turning || !this.rendition || !width || !height) return;
    if (this.#size === `${width} ${height}`) return;
    this.#size = `${width} ${height}`;
    this.#isSame = true;
    (this.rendition as { resize(width: number, height: number, cfi?: string): void }).resize(
      width,
      height,
      this.place,
    );
  }
}
