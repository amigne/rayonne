// Reads large files piece by piece.

import { ApiError, getToken, refusal } from './api';

/** A file whose parts can be read separately. */
export interface PartialFile {
  size: number;
  /** Reads the bytes from `begin` to `end`, `end` not included. */
  read(begin: number, end: number): Promise<ArrayBuffer>;
}

const FIRST = 65536;
const TRIES = 5;
/** Someone waits in front of an empty page: they are told sooner. */
const FIRST_TRIES = 3;

/**
 * Opens a file of the API. Files that the server can only send whole are
 * downloaded first.
 */
export async function openPartially(path: string, signal: AbortSignal): Promise<PartialFile> {
  const first = await insist(FIRST_TRIES, signal, () => get(path, 0, FIRST, signal));
  if (first.status !== 206) {
    const blob = await first.blob();
    return { size: blob.size, read: (begin, end) => blob.slice(begin, end).arrayBuffer() };
  }
  const size = Number(first.headers.get('Content-Range')?.split('/')[1]);
  const etag = first.headers.get('ETag') ?? undefined;
  const start = await first.arrayBuffer();
  return {
    size,
    async read(begin, end) {
      if (end <= start.byteLength) return start.slice(begin, end);
      return insist(TRIES, signal, async () =>
        (await get(path, begin, end, signal, etag)).arrayBuffer(),
      );
    },
  };
}

/** The connection of a phone comes and goes. Refusals are final. */
async function insist<T>(tries: number, signal: AbortSignal, action: () => Promise<T>): Promise<T> {
  for (let failures = 0; ;) {
    try {
      return await action();
    } catch (e) {
      failures += 1;
      const refused = e instanceof ApiError && e.status < 500;
      if (signal.aborted || refused || failures === tries) throw e;
      await new Promise((resolve) => setTimeout(resolve, 500 * 2 ** failures));
    }
  }
}

async function get(
  path: string,
  begin: number,
  end: number,
  signal: AbortSignal,
  etag?: string,
): Promise<Response> {
  const headers: Record<string, string> = { Range: `bytes=${begin}-${end - 1}` };
  const token = getToken();
  if (token) headers['Authorization'] = `Bearer ${token}`;
  // The file may have been replaced since the first part was read.
  if (etag) headers['If-Match'] = etag;
  const response = await fetch(`/api${path}`, { headers, signal, cache: 'no-store' });
  if (!response.ok) throw await refusal(response);
  return response;
}
