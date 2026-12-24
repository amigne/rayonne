import { SvelteMap } from 'svelte/reactivity';
import { api } from './api';
import type { Status } from './browse.svelte';

export interface Book {
  id: string;
  library_id: string;
  title: string;
  authors: string[];
  has_cover: boolean;
  status: Status;
  rating: number | null;
}

const PAGE = 100;

/** A list of books, loaded by parts as they are needed. */
export class BookPages {
  total = $state(0);
  /** What the last request failed with, if it did. */
  error = $state.raw<unknown>(null);
  private pages = new SvelteMap<number, Book[]>();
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
        this.asked = new Set([page]);
      }
      this.total = answer.total;
      this.pages.set(page, answer.books);
      this.error = null;
    } catch (e) {
      this.asked.delete(page);
      this.error = e;
    }
  }
}
