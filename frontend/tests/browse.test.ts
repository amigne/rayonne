import { afterEach, describe, expect, it } from 'vitest';
import {
  browse,
  choosePublications,
  countFilters,
  currentDisplay,
  currentView,
  filterParams,
  forgetBrowsing,
  noFilters,
  place,
  restoreDisplay,
  sameView,
  showView,
  sortBy,
} from '../src/lib/browse.svelte';

afterEach(forgetBrowsing);

describe('filters', () => {
  it('ask for nothing when none is set', () => {
    expect(filterParams(noFilters())).toEqual([]);
    expect(countFilters(noFilters())).toBe(0);
  });

  it('repeat a criterion for each of its values', () => {
    const filters = { ...noFilters(), author: ['Ada', 'Bob'], rating: '4' };
    filters.type = ['newspaper', 'magazine'];
    expect(filterParams(filters)).toEqual([
      ['type', 'newspaper'],
      ['type', 'magazine'],
      ['author', 'Ada'],
      ['author', 'Bob'],
      ['rating', '4'],
    ]);
    expect(countFilters(filters)).toBe(3);
  });

  it('can be the books to check', () => {
    const filters = { ...noFilters(), to_check: true };
    expect(filterParams(filters)).toEqual([['to_check', 'true']]);
    expect(countFilters(filters)).toBe(1);
  });

  it('include the whole last day, where the user is', () => {
    const filters = { ...noFilters(), from: '2026-02-28', to: '2026-02-28' };
    expect(filterParams(filters)).toEqual([
      ['added_from', new Date(2026, 1, 28).toISOString()],
      ['added_before', new Date(2026, 2, 1).toISOString()],
    ]);
  });

  it('take the days of publication as they are everywhere', () => {
    const filters = { ...noFilters(), published_from: '2024-02-29', published_to: '2024-12-31' };
    expect(filterParams(filters)).toEqual([
      ['published_from', '2024-02-29'],
      ['published_before', '2025-01-01'],
    ]);
  });

  it('put the issues of a publication in their order, unless another is asked for', () => {
    choosePublications(['Le Temps']);
    expect(browse.sort).toBe('series');
    browse.sort = 'title';
    choosePublications(['Le Temps', 'Science']);
    expect(browse.sort).toBe('title');
    choosePublications([]);
    browse.sort = 'added';
    choosePublications(['Science']);
    expect(browse.sort).toBe('added');
  });
});

describe('views', () => {
  it('bring back what was shown', () => {
    browse.mode = 'shelves';
    sortBy('rating');
    browse.filters.tag = ['sf'];
    const view = currentView();
    forgetBrowsing();
    expect(sameView(currentView(), view)).toBe(false);
    showView(view);
    expect(currentView()).toEqual(view);
    expect(browse.descending).toBe(true);
  });

  it('do not change with the filters on screen', () => {
    const view = { ...currentView(), filters: { ...noFilters(), tag: ['sf'] } };
    showView(view);
    browse.filters.tag.push('poetry');
    expect(view.filters.tag).toEqual(['sf']);
  });

  it('are the same whatever the order of the criteria', () => {
    const view = currentView();
    const reversed = Object.fromEntries(Object.entries(view.filters).reverse());
    expect(sameView(view, { ...view, filters: reversed as typeof view.filters })).toBe(true);
    expect(sameView(view, { ...view, order: 'desc' })).toBe(false);
  });
});

describe('display', () => {
  it('is restored, with the columns in their usual order', () => {
    restoreDisplay({
      mode: 'list',
      sort: 'added',
      order: 'desc',
      columns: ['status', 'author'],
      cover_size: 200,
    });
    expect(currentDisplay()).toEqual({
      mode: 'list',
      sort: 'added',
      order: 'desc',
      columns: ['author', 'status'],
      cover_size: 200,
      // Saved before this setting existed.
      inertia: 50,
    });
    expect(browse.savedDisplay).toBe(JSON.stringify(currentDisplay()));
  });

  it('keeps the usual one for a new user', () => {
    const before = currentDisplay();
    restoreDisplay(null);
    expect(currentDisplay()).toEqual(before);
  });
});

it('sorts in the direction that is most likely wanted', () => {
  sortBy('added');
  expect(browse.descending).toBe(true);
  sortBy('title');
  expect(browse.descending).toBe(false);
});

it('keeps nothing for the next user', () => {
  browse.query = 'secret';
  browse.filters.author = ['Ada'];
  place.current = { index: 3, offset: 0, page: 0 };
  forgetBrowsing();
  expect(browse.query).toBe('');
  expect(browse.filters).toEqual(noFilters());
  expect(place.current).toBeNull();
});
