import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { HiddenState } from '../src/lib/api';

const calls = vi.hoisted(() => ({
  openHidden: vi.fn(),
  showHidden: vi.fn(),
  hideHidden: vi.fn(),
  setHidden: vi.fn(),
}));
vi.mock('../src/lib/api', () => ({ api: calls }));

const none: HiddenState = { minutes: 5, seconds_left: null, libraries: [] };
const shown = (left: number | null, here = false): HiddenState => ({
  minutes: 5,
  seconds_left: left,
  libraries: ['secret'],
  here,
});

/** A page that was just loaded. */
async function page() {
  vi.resetModules();
  const { hidden } = await import('../src/lib/hidden.svelte');
  const gone = vi.fn();
  await hidden.start(gone);
  return { hidden, gone };
}
const key = (init: KeyboardEventInit = {}) =>
  new KeyboardEvent('keydown', { key: 'F8', cancelable: true, ...init });

beforeEach(() => {
  vi.useFakeTimers();
  vi.resetAllMocks();
  vi.stubGlobal('BroadcastChannel', undefined);
  calls.openHidden.mockResolvedValue(none);
  calls.hideHidden.mockResolvedValue(none);
});

describe('hidden libraries', () => {
  it('leave the key alone and ask nothing while there are none', async () => {
    const { hidden, gone } = await page();
    const press = key();
    hidden.onKey(press);
    hidden.open({ library: 'open' });
    await vi.advanceTimersByTimeAsync(600_000);
    expect(press.defaultPrevented).toBe(false);
    expect(calls.openHidden).toHaveBeenCalledTimes(1);
    expect(gone).not.toHaveBeenCalled();
  });

  it('go at the end of the delay', async () => {
    calls.showHidden.mockResolvedValue(shown(20));
    const { hidden } = await page();
    await hidden.show('password');
    expect([hidden.libraries, hidden.came, hidden.went]).toEqual([['secret'], 1, 0]);
    await vi.advanceTimersByTimeAsync(19_000);
    expect(hidden.libraries).toEqual(['secret']);
    await vi.advanceTimersByTimeAsync(2000);
    expect([hidden.libraries, hidden.went, hidden.covered]).toEqual([[], 1, false]);
  });

  it('stay while they are open, and the page says so', async () => {
    calls.showHidden.mockResolvedValue(shown(10));
    const { hidden, gone } = await page();
    await hidden.show('password');
    calls.openHidden.mockResolvedValue(shown(10, true));
    hidden.open({ book: 'one' });
    await vi.advanceTimersByTimeAsync(0);
    calls.openHidden.mockResolvedValue(shown(null, true));
    await vi.advanceTimersByTimeAsync(100_000);
    expect(calls.openHidden.mock.lastCall?.[1]).toEqual({ book: 'one' });
    expect(calls.openHidden.mock.calls.length).toBeGreaterThan(4);
    expect(hidden.libraries).toEqual(['secret']);

    // The computer slept: the server did not hear of the page.
    calls.openHidden.mockResolvedValue({ ...none, here: false });
    hidden.check();
    await vi.advanceTimersByTimeAsync(0);
    expect(hidden.covered).toBe(true);
    expect(gone).toHaveBeenCalledOnce();
  });

  it('go with one key, once the place in the book is saved', async () => {
    calls.openHidden.mockResolvedValue(shown(100));
    const { hidden, gone } = await page();
    hidden.onKey(key({ ctrlKey: true }));
    expect(hidden.covered).toBe(false);
    let saved: () => void = () => {};
    void hidden.first(new Promise<void>((done) => (saved = done)));
    const press = key();
    hidden.onKey(press);
    expect([press.defaultPrevented, hidden.covered]).toEqual([true, true]);
    await vi.advanceTimersByTimeAsync(100);
    expect(calls.hideHidden).not.toHaveBeenCalled();
    saved();
    await vi.advanceTimersByTimeAsync(0);
    expect(calls.hideHidden).toHaveBeenCalledOnce();
    expect(gone).toHaveBeenCalledOnce();
  });

  it('leave the page empty until the server has hidden them', async () => {
    calls.openHidden.mockResolvedValue(shown(100));
    const { hidden, gone } = await page();
    calls.hideHidden.mockRejectedValueOnce(new Error('no network'));
    hidden.hideNow();
    await vi.advanceTimersByTimeAsync(0);
    expect([hidden.covered, hidden.failed]).toEqual([true, true]);
    expect(gone).not.toHaveBeenCalled();
    hidden.hideNow();
    await vi.advanceTimersByTimeAsync(0);
    expect(gone).toHaveBeenCalledOnce();
  });

  it('go at once when one more is hidden', async () => {
    const { hidden, gone } = await page();
    calls.setHidden.mockResolvedValue(none);
    await hidden.add('another');
    await vi.advanceTimersByTimeAsync(0);
    expect(gone).toHaveBeenCalledOnce();
  });
});
