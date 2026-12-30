/** Moving books to another library or to the trash, from any page. */

import { get } from 'svelte/store';
import { api, ApiError, type ManyMoved, type Refused } from './api';
import type { Library } from './browse.svelte';
import { countBooks, explain, fill, t } from './i18n';
import { notices } from './notices.svelte';

export interface Moving {
  id: string;
  title: string;
  library_id: string;
}
/** Several books of a library, by their identifiers. */
export interface Many {
  books: string[];
  library_id: string;
}

export interface Asked {
  what: Moving | Many;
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
let last: string[] = [];

export const moves = {
  /** What the dialog is about, if it is open. */
  get asked(): Asked | null {
    return asked;
  },
  /** Goes up each time books have moved. */
  get done(): number {
    return done;
  },
  /** The books that moved last. */
  get last(): string[] {
    return last;
  },
  /** Asks where to move books. */
  choose(what: Moving | Many): void {
    asked = { what };
  },
  cancel(): void {
    asked = null;
  },
  /** Moves books, or asks first if people would no longer see them. */
  async move(what: Moving | Many, to: Library, confirm = false): Promise<void> {
    try {
      if ('books' in what) {
        const { id } = await api.moveBooks(what.library_id, what.books, to.id, confirm);
        const name = to.name;
        void follow(id, what.books.length, 'moving_many', 'moved_to_many', name, (books) =>
          bringBack({ books, library_id: what.library_id }, to.id),
        );
        asked = null;
        return;
      }
      await api.moveBook(what.id, to.id, confirm);
    } catch (e) {
      if (e instanceof ApiError && e.code === 'move_access_lost') {
        asked = { what, to, lost: Number(e.params?.count) };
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
    moved([what.id]);
    const text = get(fill)(get(t)('moved_to'), { title: what.title, name: to.name });
    notices.add({ text, error: false, undo: () => putBack(what) });
  },
  /** Moves books to the trash. */
  async trash({ books, library_id }: Many): Promise<void> {
    await setTrashed(library_id, books, true);
  },
};

function moved(books: string[]): void {
  last = books;
  done += 1;
}
const told = (key: string, books: number, name = ''): string =>
  get(fill)(get(t)(key), { books: get(countBooks)(books), name });

async function putBack(book: Moving): Promise<void> {
  try {
    // Nobody loses anything that they did not have before.
    await api.moveBook(book.id, book.library_id, true);
    moved([book.id]);
    const text = get(fill)(get(t)('moved_back'), { title: book.title });
    notices.add({ text, error: false });
  } catch (e) {
    notices.add({ text: get(explain)(e), error: true });
  }
}

async function bringBack({ books, library_id }: Many, from: string): Promise<void> {
  try {
    const { id } = await api.moveBooks(from, books, library_id, true);
    await follow(id, books.length, 'moving_back_many', 'moved_back_many', '');
  } catch (e) {
    notices.add({ text: get(explain)(e), error: true });
  }
}

async function setTrashed(library: string, books: string[], trashed: boolean): Promise<void> {
  try {
    const { books: changed } = await api.setTrashed(library, books, trashed);
    moved(changed);
    notices.add({
      text: told(trashed ? 'trashed_many' : 'restored_many', changed.length),
      error: false,
      ...(trashed && changed.length && { undo: () => setTrashed(library, changed, false) }),
    });
  } catch (e) {
    notices.add({ text: get(explain)(e), error: true });
  }
}

const reason = ({ error, code, params }: Refused): string =>
  get(explain)(new ApiError(400, error, code, params));
const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
/** Answers that may be missing in a row before giving up. */
const PATIENCE = 5;

/** Shows how far a move of many books is, then what it did. */
async function follow(
  id: string,
  all: number,
  doing: string,
  did: string,
  name: string,
  undo?: (books: string[]) => Promise<void>,
): Promise<void> {
  const notice = notices.add({
    text: told(doing, all, name),
    error: false,
    progress: { done: 0, all },
  });
  let state: ManyMoved | undefined;
  let missing = 0;
  while (!state?.over) {
    await wait(state ? 700 : 200);
    try {
      state = await api.manyMoved(id);
      missing = 0;
      notices.change(notice, { progress: { done: state.done, all } });
    } catch (e) {
      missing += 1;
      if (e instanceof ApiError ? e.status < 500 : false) missing = PATIENCE;
      if (missing < PATIENCE) continue;
      // Closed when someone else signs in: this is not about them.
      notices.change(notice, { text: get(explain)(e), error: true, progress: undefined });
      return;
    }
  }
  const { moved: books, stayed, stayed_count, error, interrupted } = state;
  if (books.length) moved(books);
  const why = error ? reason(error) : interrupted ? get(t)('move_interrupted') : '';
  const result = {
    text: [told(did, books.length, name), why].filter(Boolean).join(' '),
    error: stayed_count > 0 || Boolean(why),
    progress: undefined,
    stayed: {
      count: stayed_count,
      books: stayed.map(({ id, title, why }) => ({
        id,
        title: title ?? '',
        why: reason(why),
      })),
    },
    ...(books.length && undo && { undo: () => undo(books) }),
  };
  // Its progress may have been closed; the result still matters.
  if (!notices.change(notice, result) && !notices.isCleared(notice)) notices.add(result);
}
