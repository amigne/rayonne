import type { Book } from 'epubjs';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { EpubView } from '../src/lib/epub';

/** Stands for epub.js: a place is shown when the test says so. */
class FakeRendition {
  asked: { place?: string; done: () => void; fail: (e: Error) => void }[] = [];
  resized: unknown[][] = [];
  spreads: string[] = [];
  turns: string[] = [];
  destroyed = false;
  manager = { clear: vi.fn() };
  contents: unknown[] = [];
  shownViews: unknown[] = [];
  #listeners: [string, (...args: unknown[]) => void, boolean][] = [];

  on(type: string, listener: (...args: unknown[]) => void): void {
    this.#listeners.push([type, listener, false]);
  }
  once(type: string, listener: (...args: unknown[]) => void): void {
    this.#listeners.push([type, listener, true]);
  }
  emit(type: string, ...args: unknown[]): void {
    const heard = this.#listeners.filter(([of]) => of === type);
    this.#listeners = this.#listeners.filter(([of, , once]) => of !== type || !once);
    for (const [, listener] of heard) listener(...args);
  }
  display(place?: string): Promise<void> {
    return new Promise((done, fail) => this.asked.push({ place, done, fail }));
  }
  resize(...size: unknown[]): void {
    this.resized.push(size);
  }
  spread(spread: string): void {
    this.spreads.push(spread);
  }
  next(): Promise<void> {
    this.turns.push('next');
    return Promise.resolve();
  }
  prev(): Promise<void> {
    this.turns.push('prev');
    return Promise.resolve();
  }
  destroy(): void {
    this.destroyed = true;
  }
  views(): unknown[] {
    return this.shownViews;
  }
  getContents(): unknown[] {
    return this.contents;
  }
}

let renditions: FakeRendition[];
let resize: () => void;
let moved: [string, boolean][];
let selections: boolean[];
let followed: (string | null)[];
let book: Record<string, unknown>;
let keys: string[];
let view: EpubView;
let width: number;
const revoked = vi.fn();
const last = (): FakeRendition => renditions.at(-1)!;
const settle = (): Promise<unknown> => vi.advanceTimersByTimeAsync(0);

/** epub.js shows the page, and only knows later which one it is. */
async function shown(cfi: string, atEnd = false): Promise<void> {
  last().asked.at(-1)!.done();
  await settle();
  last().emit('relocated', { start: { cfi }, atEnd });
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(callback: () => void) {
        resize = callback;
      }
      observe(): void {}
      disconnect(): void {}
    },
  );
  URL.revokeObjectURL = revoked;
  renditions = [];
  moved = [];
  selections = [];
  followed = [];
  revoked.mockClear();
  keys = [];
  const el = document.createElement('div');
  width = 800;
  Object.defineProperties(el, { clientWidth: { get: () => width }, clientHeight: { value: 600 } });
  book = {
    opened: Promise.resolve(),
    on: () => {},
    destroy: () => {},
    archive: { urlCache: { a: 'blob:a' } },
    resources: { replacementUrls: ['blob:b'] },
    renderTo: () => {
      renditions.push(new FakeRendition());
      return last();
    },
  };
  view = new EpubView(book as unknown as Book, el, false, {
    renewed: () => {},
    rendered: () => {},
    moved: (...at) => moved.push(at),
    turning: () => {},
    key: (e) => keys.push(e.key),
    selected: (is) => selections.push(is),
    followed: (place) => followed.push(place),
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

test('a change of size or of pages waits until the place is known', async () => {
  const started = view.start(['saved']);
  await settle();
  resize();
  view.setDouble(true);
  last().asked[0].done();
  await settle();
  // The page is there, but epub.js would still come back to the former place.
  width = 700;
  resize();
  expect(last().resized).toEqual([]);
  expect(last().spreads).toEqual([]);
  last().emit('relocated', { start: { cfi: 'saved' } });
  expect(await started).toEqual({ place: 'saved' });
  expect(last().spreads).toEqual(['auto']);
  expect(last().asked.map((a) => a.place)).toEqual(['saved', 'saved']);
  expect(last().resized).toEqual([[700, 600, 'saved']]);
});

test('keys pressed in the text are told', async () => {
  void view.start([]);
  last().emit('keydown', { key: 'ArrowRight' });
  expect(keys).toEqual(['ArrowRight']);
});

test('going elsewhere keeps the new place when the size changes on the way', async () => {
  void view.start([]);
  await settle();
  await shown('first');
  const gone = view.go('far');
  last().asked.at(-1)!.done();
  await settle();
  const before = last().resized.length;
  width = 700;
  resize();
  expect(last().resized).toHaveLength(before);
  last().emit('relocated', { start: { cfi: 'far' } });
  expect(await gone).toBe('shown');
  expect(last().resized.at(-1)).toEqual([700, 600, 'far']);
});

test('a place that the book does not have leads back to the former one', async () => {
  void view.start([]);
  await settle();
  await shown('first');
  const gone = view.go('lost');
  await vi.advanceTimersByTimeAsync(10_000);
  expect(last().asked.at(-1)!.place).toBe('first');
  await shown('first');
  expect(await gone).toBe('lost');
  expect(view.place).toBe('first');
  expect(renditions[0].destroyed).toBe(true);
});

test('only the last place that is asked for counts', async () => {
  const started = view.start(['saved']);
  await settle();
  const gone = view.go('highlight');
  await settle();
  expect(renditions).toHaveLength(2);
  await shown('highlight');
  expect(await gone).toBe('shown');
  // At once, not when it would have failed.
  expect(await started).toBeNull();
  expect(last().destroyed).toBe(false);
});

test('the end counts once pages are turned, also while the book opens', async () => {
  void view.start([]);
  await settle();
  view.turn(true);
  expect(last().turns).toEqual([]);
  await shown('first', true);
  expect(last().turns).toEqual(['next']);
  last().emit('relocated', { start: { cfi: 'second' }, atEnd: true });
  void view.go('end');
  await shown('end', true);
  expect(moved).toEqual([
    ['first', false],
    ['second', true],
    ['end', false],
  ]);
});

test('a change of size waits for the page that is turned, and keeps the place', async () => {
  void view.start([]);
  await settle();
  await shown('first');
  view.turn(true);
  width = 700;
  resize();
  await settle();
  expect(last().resized).toEqual([]);
  last().emit('relocated', { start: { cfi: 'second' } });
  await settle();
  expect(last().resized).toEqual([[700, 600, 'second']]);
  // The page starts a little before.
  last().emit('relocated', { start: { cfi: 'before second' }, atEnd: true });
  expect(view.place).toBe('second');
  expect(moved.at(-1)).toEqual(['second', false]);
  // epub.js can tell it again, once the page is laid out.
  last().emit('relocated', { start: { cfi: 'before second' }, atEnd: true });
  expect(view.place).toBe('second');
  view.turn(true);
  last().emit('relocated', { start: { cfi: 'third' } });
  expect(view.place).toBe('third');
});

test('images and fonts leave the memory with the book', () => {
  view.close();
  expect(revoked.mock.calls.flat()).toEqual(['blob:a', 'blob:b']);
});

test('a passage is only taken when it is asked for, once it is entirely selected', async () => {
  void view.start([]);
  await settle();
  await shown('first');
  const text = document.createElement('p');
  text.textContent = 'It is a truth universally acknowledged';
  document.body.append(text);
  // As in Safari, the frame says nothing of its selection.
  last().contents = [
    { window, cfiFromRange: (range: Range) => `${range.startOffset}-${range.endOffset}` },
  ];
  const select = (end: number): void =>
    window.getSelection()!.setBaseAndExtent(text.firstChild!, 8, text.firstChild!, end);
  select(13);
  await vi.advanceTimersByTimeAsync(5000);
  select(25);
  await vi.advanceTimersByTimeAsync(300);
  expect(selections).toEqual([true]);
  // On a phone, touching the button drops the selection just before.
  window.getSelection()!.removeAllRanges();
  await vi.advanceTimersByTimeAsync(200);
  expect(view.takeSelection()).toEqual({ cfi: '8-25', excerpt: 'truth universally' });
  expect(selections).toEqual([true, false]);
  expect(view.takeSelection()).toBeNull();

  select(13);
  await vi.advanceTimersByTimeAsync(300);
  window.getSelection()!.removeAllRanges();
  await vi.advanceTimersByTimeAsync(1000);
  expect(selections).toEqual([true, false, true, false]);
  expect(view.takeSelection()).toBeNull();
  text.remove();
});

test('a book that is entirely on screen is read', async () => {
  void view.start([]);
  await settle();
  last().asked.at(-1)!.done();
  await settle();
  last().emit('relocated', { start: { cfi: 'only' }, atStart: true, atEnd: true });
  await settle();
  expect(moved).toEqual([['only', true]]);
  expect(view.isWhole).toBe(true);
});

/** Sections as epub.js makes them: it knows nothing around those outside the reading order. */
function sections(...names: [string, boolean][]) {
  const made = names.map(([href, linear]) => ({
    href,
    linear,
    url: `/OEBPS/${href}`,
    next: (): unknown => undefined,
    prev: (): unknown => undefined,
  }));
  book.spine = { each: (see: (section: unknown) => void) => made.forEach(see) };
  return made;
}

test('the pages can be turned from a note outside the reading order', async () => {
  const [one, note, two, last] = sections(
    ['one.xhtml', true],
    ['note.xhtml', false],
    ['two.xhtml', true],
    ['last.xhtml', false],
  );
  book.archive = undefined;
  await view.open();
  expect(note.next()).toBe(two);
  expect(note.prev()).toBe(one);
  expect(last.next()).toBeUndefined();
  expect(last.prev()).toBe(two);
});

test('a missing file does not shift the next ones', async () => {
  sections();
  const resources = {
    urls: ['missing.png', 'a.png', 'style.css'],
    // As epub.js leaves them.
    replacementUrls: ['blob:a', 'blob:css', 'blob:wrong'] as unknown[],
    replaceCss: vi.fn(async () => {
      expect(resources.replacementUrls).toEqual([undefined, 'blob:a', 'blob:css']);
      resources.replacementUrls[2] = 'blob:right';
    }),
  };
  Object.assign(book, {
    resources,
    resolve: (url: string) => `/OEBPS/${url}`,
    archive: { urlCache: { '/OEBPS/a.png': 'blob:a', '/OEBPS/style.css': 'blob:css' } },
  });
  await view.open();
  expect(resources.replacementUrls).toEqual([undefined, 'blob:a', 'blob:right']);
  expect(revoked.mock.calls.flat()).toEqual(['blob:wrong']);
  // Nothing to repair.
  resources.urls = ['a.png', 'style.css'];
  await view.open();
  expect(resources.replaceCss).toHaveBeenCalledOnce();
});

test('links lead to a place of the book, or to a web site in another tab', async () => {
  const [from] = sections(['a b.xhtml', true], ['notes.xhtml', false]);
  void view.start([]);
  await settle();
  const opened = vi.spyOn(window, 'open').mockReturnValue(null);
  const page = document.implementation.createHTMLDocument();
  page.body.innerHTML = `
    <a href="notes.xhtml#n1"><i>note</i></a>
    <map><area href="a%20b.xhtml" /></map>
    <svg><a xlink:href="#%C3%A9"><text>here</text></a></svg>
    <a href="gone.xhtml">gone</a>
    <a href="https://example.org/x">web</a>
    <a href="javascript:alert(1)">script</a>
    <a href="mailto:a@example.org">mail</a>
    <p>text</p>`;
  const native = vi.fn();
  page.querySelector('i')!.parentElement!.onclick = native;
  last().emit('rendered', from, { contents: { document: page } });
  const click = (selector: string): boolean =>
    page
      .querySelector(selector)!
      .dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true }));
  for (const selector of ['i', 'area', 'text', '[href^=gone]']) expect(click(selector)).toBe(false);
  expect(followed).toEqual(['notes.xhtml#n1', 'a b.xhtml', 'a b.xhtml#é', null]);
  // epub.js would follow it too.
  expect(native).not.toHaveBeenCalled();
  expect(opened).not.toHaveBeenCalled();
  expect(click('[href^=https]')).toBe(false);
  expect(opened).toHaveBeenCalledExactlyOnceWith(
    'https://example.org/x',
    '_blank',
    'noopener,noreferrer',
  );
  expect(click('[href^=javascript]')).toBe(false);
  expect(click('[href^=mailto]')).toBe(true);
  expect(click('p')).toBe(true);
  expect(opened).toHaveBeenCalledOnce();
  expect(followed).toHaveLength(4);
});

test('highlights are drawn once, and leave with the annotation', async () => {
  void view.start([]);
  await settle();
  const text = document.createElement('p');
  text.textContent = 'Some words';
  const found = document.createRange();
  found.selectNodeContents(text);
  const empty = document.createRange();
  const here = 'epubcfi(/6/4!/4/2,/1:0,/1:4)';
  const lost = 'epubcfi(/6/4!/4/90,/1:0,/1:4)';
  const cut = 'epubcfi(/6/4!/4/4,/1:0,/1:4)';
  const elsewhere = 'epubcfi(/6/8!/4/2,/1:0,/1:4)';
  const drawn: string[] = [];
  const shownView = {
    index: 1,
    contents: { range: (cfi: string) => (cfi === lost ? null : cfi === cut ? empty : found) },
    highlights: {} as Record<string, unknown>,
    highlight(cfi: string) {
      drawn.push(cfi);
      this.highlights[cfi] = {};
    },
    unhighlight(cfi: string) {
      delete this.highlights[cfi];
    },
  };
  last().shownViews = [shownView];
  view.highlight([here, lost, cut, elsewhere, 'nonsense']);
  view.highlight([here, lost]);
  expect(drawn).toEqual([here]);
  view.highlight([]);
  expect(shownView.highlights).toEqual({});
});
