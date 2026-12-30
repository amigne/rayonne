import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api } from '../src/lib/api';
import { BookPages } from '../src/lib/books.svelte';
import { browse, forgetBrowsing, noFilters, place } from '../src/lib/browse.svelte';
import {
  choiceShown,
  forgetKept,
  forgetTab,
  keepChoice,
  keepTab,
  recall,
  recalledChoice,
  takeSought,
} from '../src/lib/kept';

beforeEach(() => sessionStorage.clear());
afterEach(() => {
  vi.restoreAllMocks();
  forgetBrowsing();
  forgetKept();
});

/** What a reload leaves: only what is in the browser. */
function reload(user: string): void {
  forgetBrowsing();
  choiceShown();
  takeSought();
  recall(user);
}

describe('what was on screen', () => {
  it('is found again in the same tab', () => {
    recall('ada');
    Object.assign(browse, { libraries: ['two', 'three'], catalogue: '', query: 'moon' });
    browse.filters = { ...noFilters(), author: ['Verne'], to_check: true };
    place.current = { index: 340, offset: 12, page: 5000 };
    keepTab('book-340');
    reload('ada');
    expect(recalledChoice()).toMatchObject({ libraries: ['two', 'three'], catalogue: '' });
    expect(browse.query).toBe('moon');
    expect(browse.filters).toEqual({ ...noFilters(), author: ['Verne'], to_check: true });
    expect(place.current).toEqual({ index: 340, offset: 12, page: 5000 });
    // The libraries are only shown once it is known that they are still there.
    expect(browse.libraries).toEqual([]);
    expect(takeSought()).toBe('book-340');
    expect(takeSought()).toBe('');
  });

  it('is only the libraries in another tab', () => {
    recall('ada');
    browse.query = 'moon';
    keepChoice({ libraries: ['two'], catalogue: 'c' });
    keepTab(undefined);
    sessionStorage.clear();
    reload('ada');
    expect(recalledChoice()).toMatchObject({ libraries: ['two'], catalogue: 'c' });
    expect(browse.query).toBe('');
    expect(place.current).toBeNull();
  });

  it('is not shown to another account', () => {
    recall('ada');
    browse.query = 'moon';
    keepChoice({ libraries: ['two'], catalogue: '' });
    keepTab(undefined);
    reload('bob');
    expect(recalledChoice()).toBeNull();
    expect(browse.query).toBe('');
  });

  it('is forgotten when signing out, and not kept again', () => {
    recall('ada');
    keepChoice({ libraries: ['two'], catalogue: '' });
    keepTab(undefined);
    forgetKept();
    // The page is about to be left, which keeps what is on screen.
    keepTab(undefined);
    keepChoice({ libraries: ['two'], catalogue: '' });
    expect(sessionStorage).toHaveLength(0);
    expect(localStorage).toHaveLength(0);
  });

  it('is forgotten by this tab only when another one signs out', () => {
    recall('ada');
    keepChoice({ libraries: ['two'], catalogue: '' });
    keepTab(undefined);
    forgetTab();
    expect(sessionStorage).toHaveLength(0);
    expect(localStorage).toHaveLength(1);
  });

  it('can be unreadable or from another version', () => {
    for (const text of ['{', 'null', '3', '{"user":"ada"}']) {
      sessionStorage.setItem('rayonne_tab', text);
      localStorage.setItem('rayonne_last_libraries', text);
      reload('ada');
      expect(recalledChoice()).toBeNull();
    }
    const filters = { author: 'Verne', tag: ['sea'], unknown: ['x'], rating: 4 };
    const kept = { user: 'ada', libraries: ['two'], catalogue: '', filters, place: { index: 'x' } };
    sessionStorage.setItem('rayonne_tab', JSON.stringify(kept));
    reload('ada');
    expect(browse.filters).toEqual({ ...noFilters(), tag: ['sea'] });
    expect(browse.query).toBe('');
    expect(place.current).toBeNull();
  });

  it('is not needed: there may be no storage', () => {
    recall('ada');
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('full');
    });
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('denied');
    });
    keepTab(undefined);
    reload('ada');
    expect(recalledChoice()).toBeNull();
  });
});

describe('the place of a book', () => {
  /** `ids` are those of the whole list. */
  function listOf(ids: string[]): BookPages {
    vi.spyOn(api, 'books').mockImplementation(async (_, params) => {
      const offset = Number(new Map(params as [string, string][]).get('offset'));
      const books = ids.slice(offset, offset + 100).map((id) => ({ id }));
      return { books, total: ids.length, to_check: 0 } as never;
    });
    return new BookPages(['l'], []);
  }
  const ids = Array.from({ length: 500 }, (_, i) => `b${i}`);

  it('follows the books added or removed before it', async () => {
    expect(await listOf(ids).locate('b250', 250)).toBe(250);
    expect(await listOf(['new', ...ids]).locate('b299', 299)).toBe(300);
    expect(await listOf(ids.slice(3)).locate('b301', 301)).toBe(298);
  });

  it('stays at the same rank when the book is gone', async () => {
    expect(await listOf(ids.filter((id) => id !== 'b250')).locate('b250', 250)).toBe(250);
    expect(await listOf(ids.slice(0, 20)).locate('b250', 250)).toBe(19);
    expect(await listOf([]).locate('b250', 250)).toBe(0);
  });
});
