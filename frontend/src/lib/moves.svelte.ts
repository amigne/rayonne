/** Moving a book to another library, from any page. */

import { get } from 'svelte/store';
import { api, ApiError } from './api';
import type { Library } from './browse.svelte';
import { explain, fill, t } from './i18n';
import { notices } from './notices.svelte';

export interface Moving {
  id: string;
  title: string;
  library_id: string;
}

export interface Asked {
  book: Moving;
  /** Chosen already: the user only has to accept that people lose the book. */
  to?: Library;
  /** How many of them. */
  lost?: number;
}

/** Whether the user may change the books of a library. */
export const writes = (library: Library): boolean =>
  library.role === 'read_write' || library.role === 'admin';

let asked = $state.raw<Asked | null>(null);
let done = $state(0);
let last = '';

export const moves = {
  /** What the dialog is about, if it is open. */
  get asked(): Asked | null {
    return asked;
  },
  /** Goes up each time a book has moved. */
  get done(): number {
    return done;
  },
  /** The book that moved last. */
  get last(): string {
    return last;
  },
  /** Asks where to move a book. */
  choose(book: Moving): void {
    asked = { book };
  },
  cancel(): void {
    asked = null;
  },
  /** Moves a book, or asks first if people would no longer see it. */
  async move(book: Moving, to: Library, confirm = false): Promise<void> {
    try {
      await api.moveBook(book.id, to.id, confirm);
    } catch (e) {
      if (e instanceof ApiError && e.code === 'move_access_lost') {
        asked = { book, to, lost: Number(e.params?.count) };
        return;
      }
      asked = null;
      const there = e instanceof ApiError && e.code === 'move_duplicate' ? e.params?.id : undefined;
      notices.add({
        text: get(explain)(e),
        error: true,
        ...(there && { book: `${there}` }),
      });
      return;
    }
    asked = null;
    last = book.id;
    done += 1;
    const text = get(fill)(get(t)('moved_to'), { title: book.title, name: to.name });
    notices.add({ text, error: false, undo: () => putBack(book) });
  },
};

async function putBack(book: Moving): Promise<void> {
  try {
    // Nobody loses anything that they did not have before.
    await api.moveBook(book.id, book.library_id, true);
    last = book.id;
    done += 1;
    const text = get(fill)(get(t)('moved_back'), { title: book.title });
    notices.add({ text, error: false });
  } catch (e) {
    notices.add({ text: get(explain)(e), error: true });
  }
}
