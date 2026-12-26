import { get } from 'svelte/store';
import { expect, it } from 'vitest';
import { byline, inSeries, locale } from '../src/lib/i18n';
import { setRole, setWithoutRole, withoutRole, type People } from '../src/lib/people';

it('keeps authors and roles together', () => {
  let people: People = { authors: ['Ada', 'Bob'], roles: {} };
  expect(withoutRole(people)).toEqual(['Ada', 'Bob']);
  people = setRole(people, 'writer', ['Zoe', 'Ada']);
  expect(people.authors).toEqual(['Ada', 'Bob', 'Zoe']);
  expect(withoutRole(people)).toEqual(['Bob']);
  // Only the colours: no longer an author.
  people = setRole(people, 'colorist', ['Bob', 'Zoe']);
  expect(people).toEqual({
    authors: ['Ada', 'Zoe'],
    roles: { writer: ['Zoe', 'Ada'], colorist: ['Bob', 'Zoe'] },
  });
  people = setWithoutRole(people, ['Eve']);
  expect(people.authors).toEqual(['Ada', 'Zoe', 'Eve']);
  // Removing a role does not make someone an author without one.
  people = setRole(people, 'writer', []);
  expect(people.authors).toEqual(['Eve']);
  expect(setRole(people, 'colorist', []).authors).toEqual(['Eve']);
});

it('says the volume of a comic before its authors', () => {
  const book = { type: 'comic', authors: ['Ada', 'Bob'], series: 'Nemo', series_index: 3 } as const;
  const comic = { ...book, authors: [...book.authors] };
  expect(get(byline)(comic)).toBe('Nemo, tome 3 · Ada, Bob');
  expect(get(byline)({ ...comic, series: null })).toBe('Ada, Bob');
  expect(get(byline)({ ...comic, type: 'book' })).toBe('Ada, Bob');
  expect(get(inSeries)({ ...comic, type: 'book' })).toBe('Nemo #3');
  locale.set('en');
  expect(get(byline)({ ...comic, authors: [] })).toBe('Nemo, vol. 3');
  locale.set('fr');
});
