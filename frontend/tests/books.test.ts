import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { api } from '../src/lib/api';
import { BookPages } from '../src/lib/books.svelte';

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it('asks again for the places on screen when the number of books changes', async () => {
  let total = 1000;
  const load = vi.spyOn(api, 'books').mockImplementation(async (_, params) => {
    const offset = Number(new Map(params as [string, string][]).get('offset'));
    const books = Array.from({ length: 100 }, (_, i) => ({ id: `${total}-${offset + i}` }));
    return { books, total, to_check: 0 } as never;
  });
  const pages = new BookPages(['l'], []);
  await pages.load(150, 180);
  pages.show(150, 180);
  await vi.advanceTimersByTimeAsync(100);
  expect(pages.get(150)?.id).toBe('1000-150');
  total = 999;
  // It loads the next part, and learns that all the others have moved.
  await pages.load(300, 300);
  expect(pages.get(150)).toBeUndefined();
  await vi.advanceTimersByTimeAsync(100);
  expect(pages.get(150)?.id).toBe('999-150');
  expect(load.mock.calls.length).toBeLessThan(6);
});
