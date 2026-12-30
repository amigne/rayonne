import { getToken, refusal } from './api';
import { inTime } from './wait';

/** Without anything for this long, the connection is considered lost. */
const SILENCE_MS = 30_000;
/** How many times this long the server may take to prepare what it sends. */
const MOST_SILENCES = 10;

export interface Received {
  bytes: number;
  /** Unknown when a proxy leaves it out. */
  total: number | null;
}

/**
 * Downloads a file of the API that someone waits for, and tells how much of it came. A
 * connection that is cut, or that gives nothing for a long time, is a `TypeError`, as when
 * `fetch` has no answer. When the work of the server `isLong`, it has more time before it answers,
 * as long as it answers something else meanwhile.
 */
export async function download(
  path: string,
  signal: AbortSignal,
  onReceived: (received: Received) => void = () => {},
  isLong = false,
): Promise<Blob> {
  return (await receive(path, {}, signal, onReceived, isLong)).content;
}

/** Same, with what the server says of it. `more` are headers of the request. */
export async function receive(
  path: string,
  more: Record<string, string>,
  signal: AbortSignal,
  onReceived: (received: Received, answer: Response) => void,
  isLong = false,
): Promise<{ answer: Response; content: Blob }> {
  const stop = new AbortController();
  const leave = (): void => stop.abort();
  signal.addEventListener('abort', leave);
  if (signal.aborted) leave();
  try {
    const token = getToken();
    const headers = { ...more, ...(token && { Authorization: `Bearer ${token}` }) };
    // What a part of a file holds is not for the cache of the browser.
    const cache = more['Range'] ? 'no-store' : 'default';
    const answer = await answered(fetch(`/api${path}`, { headers, signal: stop.signal, cache }));
    if (!answer.ok) throw await refusal(answer);
    const total = Number(answer.headers.get('Content-Length')) || null;
    const parts: BlobPart[] = [];
    let bytes = 0;
    // An answer without a body is an empty file.
    const reader = (answer.body ?? new Blob([]).stream()).getReader();
    for (;;) {
      const part = await insist(reader.read());
      if (part.done) break;
      parts.push(part.value);
      bytes += part.value.byteLength;
      onReceived({ bytes, total }, answer);
    }
    if (total !== null && bytes < total) throw new TypeError('the file is not complete');
    const type = answer.headers.get('Content-Type') ?? '';
    return { answer, content: new Blob(parts, { type }) };
  } finally {
    signal.removeEventListener('abort', leave);
    // Also ends what was given up.
    stop.abort();
  }

  async function answered(asked: Promise<Response>): Promise<Response> {
    let isLost = false;
    asked.catch(() => (isLost = true));
    for (let silences = 1; ; silences++) {
      try {
        return await insist(asked);
      } catch (e) {
        if (!isLong || isLost || signal.aborted || silences === MOST_SILENCES) throw e;
        await insist(fetch('/api/health', { signal: stop.signal }));
      }
    }
  }

  /** Browsers do not all throw the same when an answer is cut. */
  async function insist<T>(work: Promise<T>): Promise<T> {
    try {
      return await inTime(work, SILENCE_MS);
    } catch (cause) {
      if (signal.aborted) throw cause;
      throw new TypeError('the connection is lost', { cause });
    }
  }
}
