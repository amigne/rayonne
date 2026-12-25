import { beforeEach, describe, expect, it, vi } from 'vitest';
import { coverVersions } from '../src/lib/books.svelte';
import { Covers } from '../src/lib/covers';

/** Requests that were made, to answer one by one. */
interface Request {
  id: string;
  signal: AbortSignal;
  answer: (size?: number) => Promise<void>;
  fail: () => Promise<void>;
}

let requests: Request[];
let revoked: string[];
const settle = () => new Promise<void>((resolve) => setTimeout(resolve));
const book = (id: string, has_cover = true) => ({ id, has_cover });
const several = (count: number, from = 0) =>
  Array.from({ length: count }, (_, i) => book(`${from + i}`));
const asked = () => requests.map(({ id }) => id);

function make(most?: { count: number; bytes: number }): Covers {
  return new Covers(
    (path, signal) =>
      new Promise((resolve, reject) => {
        signal!.addEventListener('abort', () => reject(new Error('aborted')));
        requests.push({
          id: path.split('/')[2],
          signal: signal!,
          answer: (size = 10) => (resolve(new Blob(['x'.repeat(size)])), settle()),
          fail: () => (reject(new Error('refused')), settle()),
        });
      }),
    most,
  );
}

beforeEach(() => {
  requests = [];
  revoked = [];
  coverVersions.clear();
  let made = 0;
  vi.stubGlobal('Image', class {});
  URL.createObjectURL = () => `blob:${(made += 1)}`;
  URL.revokeObjectURL = (url) => void revoked.push(url);
});

describe('covers loaded in advance', () => {
  it('come a few at a time, in order', async () => {
    const covers = make();
    covers.want([book('none', false), ...several(5)]);
    expect(asked()).toEqual(['0', '1', '2']);
    await requests[1].answer();
    expect(asked()).toEqual(['0', '1', '2', '3']);
    expect(covers.get('1')).toBe('blob:1');
    expect(covers.get('0')).toBeNull();
    await requests[0].fail();
    expect(asked()).toEqual(['0', '1', '2', '3', '4']);
    // What failed is not asked for again in advance.
    covers.want(several(5));
    expect(requests).toHaveLength(5);
  });

  it('let the one that someone waits for go first', async () => {
    const covers = make();
    covers.want(several(50));
    const cover = covers.first('40');
    expect(asked()).toEqual(['0', '1', '2', '40']);
    await requests[3].answer();
    expect(await cover).toBe('blob:1');
    // Once.
    expect(await covers.first('40')).toBe('blob:1');
    for (let i = 0; i < requests.length; i += 1) await requests[i].answer();
    expect(asked().filter((id) => id === '40')).toHaveLength(1);
    expect(requests).toHaveLength(50);
  });

  it('are given up when they are no longer needed', async () => {
    const covers = make();
    covers.want(several(50));
    covers.keep(new Set(['1', '30']));
    expect(requests.map(({ signal }) => signal.aborted)).toEqual([true, false, true]);
    await settle();
    expect(asked()).toEqual(['0', '1', '2', '30']);

    const waited = covers.first('99');
    covers.want([]);
    expect(requests[4].signal.aborted).toBe(false);
    covers.release('99');
    expect(requests[4].signal.aborted).toBe(true);
    expect(await waited).toBeNull();
    // It can be asked for again.
    void covers.first('99');
    expect(requests).toHaveLength(6);
  });

  it('are kept within a limit, the last ones used first', async () => {
    const covers = make({ count: 3, bytes: 1000 });
    for (const id of ['a', 'b', 'c']) {
      const cover = covers.first(id);
      await requests.at(-1)!.answer();
      await cover;
      covers.release(id);
    }
    await covers.first('a');
    covers.release('a');
    void covers.first('d');
    await requests.at(-1)!.answer();
    expect(revoked).toEqual(['blob:2']);
    expect(['a', 'b', 'c', 'd'].map((id) => !!covers.get(id))).toEqual([true, false, true, true]);
    covers.release('d');
    // By size too.
    void covers.first('e');
    await requests.at(-1)!.answer(985);
    expect(['a', 'c', 'd', 'e'].map((id) => !!covers.get(id))).toEqual([false, false, true, true]);
  });

  it('stop when there is no more room', async () => {
    const covers = make({ count: 100, bytes: 25 });
    covers.want(several(20));
    for (let i = 0; i < requests.length; i += 1) await requests[i].answer();
    expect(requests.length).toBeLessThan(7);
    expect(revoked).toEqual([]);
    const few = make({ count: 4, bytes: 1000 });
    requests = [];
    few.want(several(20));
    for (let i = 0; i < requests.length; i += 1) await requests[i].answer();
    expect(asked()).toEqual(['0', '1', '2', '3']);
  });

  it('are loaded again once replaced, and forgotten in the end', async () => {
    const covers = make();
    const cover = covers.first('a');
    await requests[0].answer();
    await cover;
    coverVersions.set('a', 1);
    expect(covers.get('a')).toBeNull();
    const changed = covers.first('a');
    await requests[1].answer();
    expect(await changed).toBe('blob:2');
    covers.clear();
    expect(covers.get('a')).toBeNull();
    expect(revoked.sort()).toEqual(['blob:1', 'blob:2']);
  });
});
