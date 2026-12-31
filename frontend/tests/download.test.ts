import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { ApiError } from '../src/lib/api';
import { download, type Received } from '../src/lib/download';

/** An answer whose parts are sent by the test. */
function answering(headers: Record<string, string> = {}) {
  let body!: ReadableStreamDefaultController<Uint8Array>;
  const stream = new ReadableStream<Uint8Array>({
    start: (controller) => void (body = controller),
  });
  const get = vi.fn(async (_: string, options: RequestInit) => {
    options.signal!.addEventListener('abort', () => {
      try {
        body.error(new DOMException('aborted', 'AbortError'));
      } catch {
        /* it was over */
      }
    });
    return new Response(stream, { headers });
  });
  vi.stubGlobal('fetch', get);
  return { body, get };
}
const bytes = (text: string) => new TextEncoder().encode(text);

describe('a download', () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it('tells how much came', async () => {
    const { body } = answering({ 'Content-Length': '6' });
    const told: Received[] = [];
    const file = download('/file', new AbortController().signal, (now) => told.push(now));
    body.enqueue(bytes('ab'));
    body.enqueue(bytes('cdef'));
    body.close();
    expect((await file).size).toBe(6);
    expect(told).toEqual([
      { bytes: 2, total: 6 },
      { bytes: 6, total: 6 },
    ]);
  });

  it('does without the size', async () => {
    const { body } = answering();
    const told = vi.fn();
    const file = download('/file', new AbortController().signal, told);
    body.enqueue(bytes('ab'));
    body.close();
    expect((await file).size).toBe(2);
    expect(told).toHaveBeenCalledWith({ bytes: 2, total: null }, expect.anything());
  });

  it('fails when it is cut, whatever the browser says', async () => {
    const cut = answering({ 'Content-Length': '6' });
    const file = download('/file', new AbortController().signal);
    cut.body.enqueue(bytes('ab'));
    cut.body.error(new DOMException('cut', 'AbortError'));
    await expect(file).rejects.toBeInstanceOf(TypeError);

    const short = answering({ 'Content-Length': '6' });
    const other = download('/file', new AbortController().signal);
    short.body.enqueue(bytes('ab'));
    short.body.close();
    await expect(other).rejects.toBeInstanceOf(TypeError);
  });

  it('gives up after a long silence, not when it is only slow', async () => {
    const { body, get } = answering();
    const file = download('/file', new AbortController().signal);
    const end = expect(file).rejects.toBeInstanceOf(TypeError);
    const signal = () => get.mock.calls[0][1].signal!;
    for (let i = 0; i < 4; i++) {
      await vi.advanceTimersByTimeAsync(20_000);
      body.enqueue(bytes('a'));
    }
    expect(signal().aborted).toBe(false);
    await vi.advanceTimersByTimeAsync(31_000);
    await end;
    expect(signal().aborted).toBe(true);
  });

  it('waits for a long work while the server answers, not after', async () => {
    let isThere = true;
    let send!: (answer: Response) => void;
    const get = vi.fn((path: string) => {
      if (path !== '/api/health') return new Promise<Response>((done) => (send = done));
      return isThere ? Promise.resolve(new Response()) : new Promise<Response>(() => {});
    });
    vi.stubGlobal('fetch', get);
    const ask = () => download('/page', new AbortController().signal, undefined, true);
    const page = ask();
    await vi.advanceTimersByTimeAsync(100_000);
    send(new Response('page'));
    expect((await page).size).toBe(4);
    // The work is asked for once.
    expect(get.mock.calls.filter(([path]) => path === '/api/page')).toHaveLength(1);

    const lost = expect(ask()).rejects.toBeInstanceOf(TypeError);
    await vi.advanceTimersByTimeAsync(40_000);
    isThere = false;
    await vi.advanceTimersByTimeAsync(61_000);
    await lost;

    isThere = true;
    const endless = expect(ask()).rejects.toBeInstanceOf(TypeError);
    await vi.advanceTimersByTimeAsync(301_000);
    await endless;
  });

  it('stops when the reader is left', async () => {
    const { get } = answering();
    const leaving = new AbortController();
    const file = download('/file', leaving.signal);
    const end = expect(file).rejects.toMatchObject({ name: 'AbortError' });
    await vi.advanceTimersByTimeAsync(10);
    leaving.abort();
    await end;
    expect(get.mock.calls[0][1].signal!.aborted).toBe(true);
  });

  it('keeps what the server refused', async () => {
    vi.stubGlobal('fetch', async () => new Response('{"code":"gone"}', { status: 404 }));
    const file = download('/file', new AbortController().signal);
    await expect(file).rejects.toBeInstanceOf(ApiError);
  });
});
