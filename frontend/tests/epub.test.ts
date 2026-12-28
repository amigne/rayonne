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
  next(): void {
    this.turns.push('next');
  }
  prev(): void {
    this.turns.push('prev');
  }
  destroy(): void {
    this.destroyed = true;
  }
}

let renditions: FakeRendition[];
let resize: () => void;
let moved: [string, boolean][];
let view: EpubView;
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
  const el = document.createElement('div');
  Object.defineProperties(el, { clientWidth: { value: 800 }, clientHeight: { value: 600 } });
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
    selected: () => {},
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
  resize();
  expect(last().resized).toEqual([]);
  expect(last().spreads).toEqual([]);
  last().emit('relocated', { start: { cfi: 'saved' } });
  expect(await started).toEqual({ place: 'saved' });
  expect(last().spreads).toEqual(['auto']);
  expect(last().asked.map((a) => a.place)).toEqual(['saved', 'saved']);
  expect(last().resized).toEqual([[800, 600, 'saved']]);
});

test('going elsewhere keeps the new place when the size changes on the way', async () => {
  void view.start([]);
  await settle();
  await shown('first');
  const gone = view.go('far');
  last().asked.at(-1)!.done();
  await settle();
  const before = last().resized.length;
  resize();
  expect(last().resized).toHaveLength(before);
  last().emit('relocated', { start: { cfi: 'far' } });
  expect(await gone).toBe('shown');
  expect(last().resized.at(-1)).toEqual([800, 600, 'far']);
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
  await vi.advanceTimersByTimeAsync(10_000);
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

test('images and fonts leave the memory with the book', () => {
  view.close();
  expect(revoked.mock.calls.flat()).toEqual(['blob:a', 'blob:b']);
});
