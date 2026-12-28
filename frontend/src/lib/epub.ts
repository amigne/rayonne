import type { Book, Contents, Location, Rendition } from 'epubjs';
import { inTime } from './wait';

/** epub.js waits for ever for a place that the book does not have. */
const DISPLAY_MS = 10_000;
/** And for ever for some files that are damaged. */
const OPEN_MS = 60_000;
/** Between the moment when a page is shown and that when epub.js knows which one it is. */
const LOCATE_MS = 2_000;

export interface EpubEvents {
  /** There is a new rendition, that knows nothing of the former one. */
  renewed: () => void;
  rendered: () => void;
  /** `atEnd` tells that pages were turned up to the end. */
  moved: (cfi: string, atEnd: boolean) => void;
  turning: () => void;
  selected: (range: string, contents: Contents) => void;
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

  #book: Book;
  #el: HTMLElement;
  #events: EpubEvents;
  #failed: Promise<never>;
  #resizing: ResizeObserver;
  /** Each search of a place has a number: only the last one counts. */
  #last = 0;
  #isGoing = false;
  #isClosed = false;
  #hasTurned = false;
  /** Pages were turned meanwhile, forward or not. */
  #turn: boolean | null = null;
  #double: boolean;
  #shownDouble: boolean;
  #error: unknown;

  constructor(book: Book, el: HTMLElement, double: boolean, events: EpubEvents) {
    this.#book = book;
    this.#el = el;
    this.#events = events;
    this.#double = this.#shownDouble = double;
    this.#failed = new Promise((_, reject) => book.on('openFailed', reject));
    this.#failed.catch(() => {});
    this.#resizing = new ResizeObserver(() => this.#fit());
    this.#resizing.observe(el);
  }

  async open(): Promise<void> {
    // Not `ready`, which never comes when the table of contents is missing.
    await inTime(Promise.race([this.#book.opened, this.#failed]), OPEN_MS);
    // epub.js only has it with the table of contents, but always looks into it.
    (this.#book as { pageList?: unknown }).pageList ??= { pageFromCfi: () => -1, destroy() {} };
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
    }
    throw this.#error;
  }

  /** Goes to a place, or comes back when the book does not have it. */
  async go(place: string): Promise<'shown' | 'lost' | 'left'> {
    const from = this.place;
    const end = await this.#show(place);
    if (end !== 'lost') return end;
    this.#turn = null;
    const back = await this.#show(from);
    if (back === 'lost') throw this.#error;
    return back === 'shown' ? 'lost' : 'left';
  }

  turn(forward: boolean): void {
    if (this.#isGoing) {
      this.#turn = forward;
      return;
    }
    this.#hasTurned = forward;
    this.#events.turning();
    void (forward ? this.rendition?.next() : this.rendition?.prev());
  }

  setDouble(double: boolean): void {
    this.#double = double;
    if (this.#isGoing || !this.rendition || !this.place || double === this.#shownDouble) return;
    this.#shownDouble = double;
    this.rendition.spread(double ? 'auto' : 'none');
    // As epub.js itself does when the direction changes.
    (this.rendition as Rendition & { manager?: { clear(): void } }).manager?.clear();
    void this.rendition.display(this.place);
  }

  close(): void {
    this.#isClosed = true;
    this.#resizing.disconnect();
    // epub.js forgets their addresses, but keeps the images and the fonts.
    const { archive, resources } = this.#book as unknown as {
      archive?: { urlCache?: Record<string, string> };
      resources?: { replacementUrls?: string[] };
    };
    const urls = [...Object.values(archive?.urlCache ?? {}), ...(resources?.replacementUrls ?? [])];
    try {
      this.rendition?.destroy();
      this.#book.destroy();
    } catch {
      /* not opened yet */
    }
    for (const url of urls) if (url?.startsWith('blob:')) URL.revokeObjectURL(url);
  }

  async #show(place: string | undefined): Promise<'shown' | 'lost' | 'left'> {
    const mine = ++this.#last;
    const isLeft = (): boolean => this.#isClosed || mine !== this.#last;
    if (isLeft()) return 'left';
    // One that looks for a place does nothing else until it finds it.
    const on = this.#isGoing || !this.rendition ? this.#renew() : this.rendition;
    this.#isGoing = true;
    this.#hasTurned = false;
    try {
      const failed = new Promise<never>((_, reject) => on.once('displayerror', reject));
      const shown = Promise.race([on.display(place), failed]);
      await inTime(shown, place ? DISPLAY_MS : OPEN_MS);
      if (isLeft()) return 'left';
      const located = new Promise<void>((resolve) => on.once('relocated', () => resolve()));
      await inTime(located, LOCATE_MS).catch(() => {});
    } catch (e) {
      this.#error = e;
      return isLeft() ? 'left' : 'lost';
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
    this.rendition?.destroy();
    this.#shownDouble = this.#double;
    // With its size in pixels, epub.js does not follow that of the window by itself.
    const on = this.#book.renderTo(this.#el, {
      width: this.#el.clientWidth,
      height: this.#el.clientHeight,
      spread: this.#double ? 'auto' : 'none',
      resizeOnOrientationChange: false,
    });
    this.rendition = on;
    this.#events.renewed();
    on.on('relocated', (at: Location) => {
      const cfi = at?.start?.cfi;
      if (!cfi || this.rendition !== on) return;
      this.place = cfi;
      this.#events.moved(cfi, this.#hasTurned && at.atEnd === true);
    });
    on.on('selected', this.#events.selected);
    on.on('rendered', this.#events.rendered);
    return on;
  }

  #fit(): void {
    const { clientWidth: width, clientHeight: height } = this.#el;
    if (this.#isGoing || !this.rendition || !width || !height) return;
    // Nothing happens when the size is the same.
    (this.rendition as { resize(width: number, height: number, cfi?: string): void }).resize(
      width,
      height,
      this.place,
    );
  }
}
