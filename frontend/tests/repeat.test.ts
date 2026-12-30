import { afterEach, expect, test, vi } from 'vitest';
import { repeat } from '../src/lib/repeat';

afterEach(() => vi.useRealTimers());

test('waits for the end of a work before the next one', async () => {
  vi.useFakeTimers();
  let end = (): void => {};
  const work = vi.fn(() => new Promise<void>((done) => (end = done)));
  const stop = repeat(work, 1000);
  await vi.advanceTimersByTimeAsync(5000);
  expect(work).toHaveBeenCalledTimes(1);
  end();
  await vi.advanceTimersByTimeAsync(1000);
  expect(work).toHaveBeenCalledTimes(2);
  // What ends after the stop does not start again.
  stop();
  end();
  await vi.advanceTimersByTimeAsync(5000);
  expect(work).toHaveBeenCalledTimes(2);
});

test('goes on after a work that never ends, or that fails', async () => {
  vi.useFakeTimers();
  const work = vi.fn<() => Promise<void>>(() => new Promise(() => {}));
  const stop = repeat(work, 1000);
  await vi.advanceTimersByTimeAsync(30_000);
  expect(work).toHaveBeenCalledTimes(1);
  work.mockRejectedValue(new Error('offline'));
  await vi.advanceTimersByTimeAsync(1000);
  expect(work).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(1000);
  expect(work).toHaveBeenCalledTimes(3);
  stop();
});
