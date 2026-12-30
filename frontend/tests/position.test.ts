import { describe, expect, it, vi } from 'vitest';
import { api, setToken } from '../src/lib/api';

const answer = (data: unknown) =>
  new Response(JSON.stringify(data), { headers: { 'Content-Type': 'application/json' } });

describe('reading positions', () => {
  it('are sent with the format and the session', () => {
    const fetch = vi.fn(async () => answer({}));
    vi.stubGlobal('fetch', fetch);
    setToken('abc');
    api.putPosition('42', 'EPUB', { cfi: 'x' }, true);
    const [path, options] = fetch.mock.calls[0] as unknown as [string, RequestInit];
    expect(path).toBe('/api/books/42/position');
    expect(options.method).toBe('PUT');
    expect(options.headers).toMatchObject({ Authorization: 'Bearer abc' });
    expect(JSON.parse(options.body as string)).toEqual({
      format: 'EPUB',
      position: { cfi: 'x' },
      finished: true,
    });
  });

  it('are saved before books are listed, since they change their status', async () => {
    let saved = () => {};
    const fetch = vi.fn((path: string) =>
      path.endsWith('/position')
        ? new Promise<Response>((resolve) => (saved = () => resolve(answer({}))))
        : Promise.resolve(answer({ books: [], total: 0 })),
    );
    vi.stubGlobal('fetch', fetch);
    api.putPosition('42', 'EPUB', {}, false);
    const books = api.books(['1'], []);
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(fetch).toHaveBeenCalledTimes(1);
    saved();
    await books;
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it('do not prevent listing books when they cannot be saved', async () => {
    vi.stubGlobal(
      'fetch',
      vi.fn((path: string) =>
        path.endsWith('/position')
          ? Promise.reject(new TypeError('offline'))
          : Promise.resolve(answer({ books: [], total: 0 })),
      ),
    );
    await expect(api.putPosition('42', 'EPUB', {}, false)).rejects.toThrow('offline');
    await expect(api.books(['1'], [])).resolves.toEqual({ books: [], total: 0 });
  });
});
