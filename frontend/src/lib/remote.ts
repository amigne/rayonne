// Reads large files piece by piece.

import { ApiError } from './api';
import { receive, type Received } from './download';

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
 * downloaded first, and `onReceived` then tells how much of it came.
 */
export async function openPartially(
  path: string,
  signal: AbortSignal,
  onReceived?: (received: Received) => void,
): Promise<PartialFile> {
  const { answer, content } = await insist(FIRST_TRIES, signal, () =>
    get(path, 0, FIRST, signal, undefined, onReceived),
  );
  if (answer.status !== 206) return inMemory(content);
  const size = Number(answer.headers.get('Content-Range')?.split('/')[1]);
  const etag = answer.headers.get('ETag') ?? undefined;
  const start = await content.arrayBuffer();
  return {
    size,
    async read(begin, end) {
      if (end <= start.byteLength) return start.slice(begin, end);
      return insist(TRIES, signal, async () =>
        (await get(path, begin, end, signal, etag)).content.arrayBuffer(),
      );
    },
  };
}

/** A file that is here already. */
export function inMemory(content: Blob): PartialFile {
  const read = (begin: number, end: number) => content.slice(begin, end).arrayBuffer();
  return { size: content.size, read };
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

function get(
  path: string,
  begin: number,
  end: number,
  signal: AbortSignal,
  etag?: string,
  onReceived: (received: Received) => void = () => {},
): Promise<{ answer: Response; content: Blob }> {
  const headers: Record<string, string> = { Range: `bytes=${begin}-${end - 1}` };
  // The file may have been replaced since the first part was read.
  if (etag) headers['If-Match'] = etag;
  return receive(path, headers, signal, (received, answer) => {
    if (answer.status !== 206) onReceived(received);
  });
}
