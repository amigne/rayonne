import { getToken, refusal } from './api';
import { inTime } from './wait';

/** Without anything for this long, the connection is considered lost. */
const SILENCE_MS = 30_000;

export interface Received {
  bytes: number;
  /** Unknown when a proxy leaves it out. */
  total: number | null;
}

/**
 * Downloads a file of the API that someone waits for, and tells how much of it came. A
 * connection that is cut, or that gives nothing for a long time, is a `TypeError`, as when
 * `fetch` has no answer.
 */
export async function download(
  path: string,
  signal: AbortSignal,
  onReceived: (received: Received) => void = () => {},
): Promise<Blob> {
  const stop = new AbortController();
  const leave = (): void => stop.abort();
  signal.addEventListener('abort', leave);
  if (signal.aborted) leave();
  try {
    const token = getToken();
    const headers: Record<string, string> = token ? { Authorization: `Bearer ${token}` } : {};
    const answer = await insist(fetch(`/api${path}`, { headers, signal: stop.signal }));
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
      onReceived({ bytes, total });
    }
    if (total !== null && bytes < total) throw new TypeError('the file is not complete');
    return new Blob(parts, { type: answer.headers.get('Content-Type') ?? '' });
  } finally {
    signal.removeEventListener('abort', leave);
    // Also ends what was given up.
    stop.abort();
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
