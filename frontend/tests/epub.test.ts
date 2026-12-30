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
  getContents(): unknown[] {
    return this.contents;
  }
}

let renditions: FakeRendition[];
let resize: () => void;
let moved: [string, boolean][];
let selections: boolean[];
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
  keys = [];
  const el = document.createElement('div');
  width = 800;
  Object.defineProperties(el, { clientWidth: { get: () => width }, clientHeight: { value: 600 } });
  const book = {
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
  // Following a link to the end is not reading up to there.
  last().emit('relocated', { start: { cfi: 'end' }, atEnd: true });
  expect(moved.at(-1)).toEqual(['end', false]);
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
