import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { inTime } from '../src/lib/wait';

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const never = (): Promise<never> => new Promise(() => {});

test('what ends in time gives its result, or its error', async () => {
  await expect(inTime(Promise.resolve(3), 1000)).resolves.toBe(3);
  await expect(inTime(Promise.reject(new Error('no')), 1000)).rejects.toThrow('no');
  expect(vi.getTimerCount()).toBe(0);
});

test('only the time on screen counts', async () => {
  const shown = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
  const failed = vi.fn();
  const waiting = inTime(never(), 1000).catch(failed);
  await vi.advanceTimersByTimeAsync(60_000);
  expect(failed).not.toHaveBeenCalled();
  shown.mockReturnValue('visible');
  await vi.advanceTimersByTimeAsync(750);
  expect(failed).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(250);
  await waiting;
  expect(failed).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});
