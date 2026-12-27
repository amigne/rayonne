// Parts of the interface that are only loaded when they are needed, and may not be there:
// their names change with each version of the server.

import type { Destination } from './search';

export type Reason = 'new_version' | 'no_answer' | 'unknown';

/** Why a part could not be loaded: this page may be older than the server. */
export async function whyMissing(): Promise<Reason> {
  const script = document.querySelector('script[type=module][src]')?.getAttribute('src');
  try {
    const answer = await fetch('/', { cache: 'no-store' });
    const page = await answer.text();
    // Something else than Rayonne may answer, such as a proxy.
    if (!answer.ok || !script || !page.includes('id="app"')) return 'unknown';
    return page.includes(script) ? 'unknown' : 'new_version';
  } catch {
    return 'no_answer';
  }
}

/** A document being read. */
export interface Reading {
  bookId: string;
  format: string;
  passage?: Destination;
}

const KEY = 'rayonne_reading';

/**
 * Loads the page again, then comes back to this document. A browser can remember that a
 * file did not load: only a new page is sure to ask for it again.
 */
export function reloadAt(reading: Reading, reload = () => window.location.reload()): void {
  try {
    sessionStorage.setItem(KEY, JSON.stringify(reading));
  } catch {
    // No storage: the person opens the document again.
  }
  reload();
}

/** The document to come back to, once. */
export function takeReading(): Reading | null {
  try {
    const kept = sessionStorage.getItem(KEY);
    sessionStorage.removeItem(KEY);
    return kept ? (JSON.parse(kept) as Reading) : null;
  } catch {
    return null;
  }
}
