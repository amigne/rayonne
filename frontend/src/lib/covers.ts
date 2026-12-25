import { authBlob } from './api';
import { coverVersions } from './books.svelte';

/** A cover to load: that of a book that has one. */
export interface Wanted {
  id: string;
  has_cover: boolean;
}

interface Entry {
  request: AbortController;
  /** Address of the image once it is loaded, or nothing if it cannot be. */
  url: Promise<string | null>;
  loaded?: { url: string; size: number };
}

/** Covers loaded in advance at the same time: the rest of the page needs the network too. */
const AT_ONCE = 3;
/** What is kept: many shelves, but not a whole library. */
const MOST = { count: 400, bytes: 40_000_000 };

/** Makes sure that the image can be drawn at once. */
async function decode(url: string): Promise<void> {
  const image = new Image();
  image.src = url;
  await image.decode?.();
}

/**
 * Covers loaded before they are shown, for books that come off their shelf. The last ones
 * used are kept, so that they are not loaded again.
 */
export class Covers {
  /** From the least recently used. A cover that was replaced has another key. */
  private entries = new Map<string, Entry>();
  private queue: string[] = [];
  /** Those of the shelves around, and those that a pointer waits for. */
  private wanted = new Set<string>();
  private awaited = new Set<string>();
  /** Not asked for again in advance. */
  private failed = new Set<string>();
  private loading = 0;
  private bytes = 0;

  constructor(
    private load = authBlob,
    private most = MOST,
  ) {}

  private key = (id: string): string => `${id} ${coverVersions.get(id) ?? 0}`;

  /** The address of a cover that is already loaded. */
  get(id: string): string | null {
    return this.entries.get(this.key(id))?.loaded?.url ?? null;
  }

  /** Loads these covers, a few at a time and in this order, and gives up the others. */
  want(books: Wanted[]): void {
    const keys = books.filter((book) => book.has_cover).map((book) => this.key(book.id));
    // More would push the first ones out.
    this.wanted = new Set(keys.slice(0, this.most.count));
    this.queue = [...this.wanted].filter((key) => !this.entries.has(key) && !this.failed.has(key));
    this.giveUp();
    this.next();
  }

  /** Gives up what is not for one of these books, without asking for more. */
  keep(ids: ReadonlySet<string>): void {
    const kept = (key: string) => ids.has(key.split(' ')[0]);
    this.wanted = new Set([...this.wanted].filter(kept));
    this.queue = this.queue.filter(kept);
    this.giveUp();
  }

  /** Loads a cover before all others. Gives its address once it can be drawn. */
  async first(id: string): Promise<string | null> {
    const key = this.key(id);
    this.awaited.add(key);
    this.queue = this.queue.filter((other) => other !== key);
    const entry = this.entries.get(key) ?? this.start(key);
    // It was just used.
    this.entries.delete(key);
    this.entries.set(key, entry);
    const url = await entry.url;
    if (url) await decode(url).catch(() => undefined);
    return url;
  }

  /** The cover asked for with `first` is no longer needed. */
  release(id: string): void {
    this.awaited.delete(this.key(id));
    this.giveUp();
  }

  /** Forgets everything, such as when the user signs out. */
  clear(): void {
    this.wanted.clear();
    this.awaited.clear();
    this.failed.clear();
    this.queue = [];
    this.giveUp();
    for (const key of [...this.entries.keys()]) this.remove(key);
  }

  private start(key: string): Entry {
    const request = new AbortController();
    const id = key.split(' ')[0];
    const entry: Entry = { request, url: Promise.resolve(null) };
    entry.url = this.load(`/books/${id}/cover`, request.signal).then(
      (blob) => {
        if (request.signal.aborted) return null;
        entry.loaded = { url: URL.createObjectURL(blob), size: blob.size };
        this.bytes += blob.size;
        this.failed.delete(key);
        this.makeRoom();
        return entry.loaded.url;
      },
      () => {
        if (this.entries.get(key) === entry) {
          this.entries.delete(key);
          this.failed.add(key);
        }
        return null;
      },
    );
    this.entries.set(key, entry);
    return entry;
  }

  /** Goes on with the queue. */
  private next(): void {
    while (this.loading < AT_ONCE && this.queue.length && this.bytes < this.most.bytes) {
      const { url } = this.start(this.queue.shift()!);
      this.loading += 1;
      void url.then(() => {
        this.loading -= 1;
        this.next();
      });
    }
  }

  private needed = (key: string): boolean => this.wanted.has(key) || this.awaited.has(key);

  /** Stops the requests whose answer is no longer needed. */
  private giveUp(): void {
    for (const [key, entry] of [...this.entries]) {
      if (!entry.loaded && !this.needed(key)) this.remove(key);
    }
    this.makeRoom();
  }

  /** Removes the covers that were not used for the longest time. */
  private makeRoom(): void {
    const { count, bytes } = this.most;
    for (const [key, entry] of [...this.entries]) {
      if (this.entries.size <= count && this.bytes <= bytes) return;
      if (entry.loaded && !this.needed(key)) this.remove(key);
    }
  }

  private remove(key: string): void {
    const entry = this.entries.get(key);
    if (!entry) return;
    this.entries.delete(key);
    entry.request.abort();
    if (entry.loaded) {
      URL.revokeObjectURL(entry.loaded.url);
      this.bytes -= entry.loaded.size;
    }
  }
}

export const covers = new Covers();
