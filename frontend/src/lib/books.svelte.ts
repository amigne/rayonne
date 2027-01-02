import { SvelteMap } from 'svelte/reactivity';
import { api } from './api';
import type { DocumentType, Status } from './browse.svelte';
import { MAX_CHOSEN } from './choosing';
import type { Issue } from './issues';

export interface Book {
  id: string;
  library_id: string;
  type: DocumentType;
  title: string;
  authors: string[];
  series: string | null;
  series_index: number;
  /** Only for newspapers and magazines. */
  issue: Issue | null;
  tags: string[];
  languages: string[];
  publisher: string | null;
  /** YYYY-MM-DD */
  published: string | null;
  added: string;
  formats: string[];
  pages: number | null;
  has_cover: boolean;
  /** #rrggbb */
  cover_color: string | null;
  status: Status;
  rating: number | null;
  /** It has doubtful values. */
  to_check: boolean;
}

const replaced = new SvelteMap<string, number>();
let allReplaced = $state(0);

/** Another one each time that the cover of a book is replaced: its address stays the same. */
export const coverVersion = (id: string): string => `${allReplaced}.${replaced.get(id) ?? 0}`;

export function coverReplaced(id: string): void {
  replaced.set(id, (replaced.get(id) ?? 0) + 1);
}
/** Nobody knows which ones. */
export function coversReplaced(): void {
  allReplaced += 1;
}

const PAGE = 100;

/** A list of books, loaded by parts as they are needed. */
export class BookPages {
  total = $state(0);
  /** Those among them that have doubtful values. */
  toCheck = $state(0);
  /** What the last request failed with, if it did. */
  error = $state.raw<unknown>(null);
  private pages = new SvelteMap<number, Book[]>();
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- reading it must not ask again when it changes
  private asked = new Set<number>();
  private libraries: string[];
  private params: [string, string][];

  constructor(libraries: string[], params: [string, string][]) {
    this.libraries = libraries;
    this.params = params;
  }

  /** The book at this place, if it is loaded. */
  get(index: number): Book | undefined {
    return this.pages.get(Math.floor(index / PAGE))?.[index % PAGE];
  }

  /** A book by its identifier, if it is loaded. */
  find(id: string): Book | undefined {
    return [...this.pages.values()].flat().find((book) => book.id === id);
  }

  /** Where a book is now, if it is still near this place; otherwise the same place. */
  async locate(id: string, index: number): Promise<number> {
    await this.load(index, index);
    const near = Math.max(0, Math.min(index, this.total - 1));
    if (!this.total || this.get(near)?.id === id) return near;
    await this.load(near - PAGE, Math.min(near + PAGE, this.total - 1));
    for (const [page, books] of this.pages) {
      const at = books.findIndex((book) => book.id === id);
      if (at >= 0) return page * PAGE + at;
    }
    return near;
  }

  /** The identifiers of the books between two places, up to as many as can be chosen. */
  async ids(first: number, last: number): Promise<string[]> {
    const count = Math.min(last - first + 1, MAX_CHOSEN);
    const known = Array.from({ length: count }, (_, i) => this.get(first + i)?.id);
    if (known.every((id) => id !== undefined)) return known;
    return (await api.bookIds(this.libraries[0], this.params, first, count)).books;
  }

  private seen: [number, number] = [0, 0];
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** Loads the books between two places, on screen, and as many before and after.
   * Not at once: dragging the scroll bar goes through thousands of books. */
  show(first: number, last: number): void {
    this.seen = [first, last];
    this.timer ??= setTimeout(() => {
      this.timer = undefined;
      const [from, to] = this.seen;
      void this.load(from - (to - from), Math.min(to + (to - from), this.total - 1));
    }, 100);
  }

  /** Loads what is missing between two places. */
  async load(first: number, last: number): Promise<void> {
    const wanted: number[] = [];
    for (let page = Math.floor(Math.max(0, first) / PAGE); page <= last / PAGE; page += 1) {
      if (!this.asked.has(page)) wanted.push(page);
    }
    await Promise.all(wanted.map((page) => this.loadPage(page)));
  }

  private async loadPage(page: number): Promise<void> {
    this.asked.add(page);
    try {
      const answer = await api.books(this.libraries, [
        ...this.params,
        ['limit', `${PAGE}`],
        ['offset', `${page * PAGE}`],
      ]);
      if (this.pages.size && answer.total !== this.total) {
        // Books came or went: the other parts have moved.
        this.pages.clear();
        // eslint-disable-next-line svelte/prefer-svelte-reactivity -- as above
        this.asked = new Set([page]);
        // Those on screen would stay empty until the list is scrolled.
        this.show(...this.seen);
      }
      this.total = answer.total;
      this.toCheck = answer.to_check;
      this.pages.set(page, answer.books);
      this.error = null;
    } catch (e) {
      this.asked.delete(page);
      this.error = e;
    }
  }
}
