import { get } from 'svelte/store';
import { describe, expect, it } from 'vitest';
import type { BookRecord } from '../src/lib/api';
import {
  currentValue,
  editFor,
  reasonText,
  sameValue,
  sourceNames,
  takenFrom,
  valueText,
  type CheckedField,
  type FieldValue,
} from '../src/lib/completion';
import { locale } from '../src/lib/i18n';

const book = {
  type: 'book',
  title: 'Dune',
  authors: ['Frank Herbert'],
  roles: {},
  series: 'Dune',
  series_index: 1,
  publisher: null,
  pubdate: '1965-08-01T00:00:00Z',
  languages: [],
  isbn: null,
  identifiers: [
    { type: 'isbn', val: '9782070360024' },
    { type: 'goodreads', val: '1' },
  ],
} as unknown as BookRecord;

const issue = {
  type: 'magazine',
  series: 'Science',
  series_index: 1,
  pubdate: '2026-03-01T00:00:00Z',
  identifiers: [],
  issue: { publication: 'Science', issn: null, number: null, date: '2026-03', edition: null },
} as unknown as BookRecord;

describe('the values of an issue', () => {
  it('are about the issue and its publication', () => {
    expect(currentValue(issue, 'pubdate')).toBe('2026-03');
    expect(currentValue(issue, 'number')).toBeNull();
    const now = currentValue(issue, 'series');
    expect(sameValue(now, { name: 'Science', index: null })).toBe(true);
    // Another publication with the same name.
    const other = { name: 'Science', index: null, issn: '0036-8075' };
    expect(sameValue(now, other)).toBe(false);
    const values: [CheckedField, FieldValue][] = [
      ['series', other],
      ['number', '12'],
      ['pubdate', '2026-W11'],
      ['type', 'newspaper'],
    ];
    expect(editFor(issue, new Map(values))).toEqual({
      type: 'newspaper',
      series: 'Science',
      issue: { issn: '0036-8075', number: '12', date: '2026-W11' },
    });
  });

  it('are explained in other words than those of a book', () => {
    locale.set('en');
    expect(get(valueText)('pubdate', '2026-03')).toBe('March 2026');
    expect(get(valueText)('type', 'magazine')).toBe('Magazine');
    const series = { name: 'Science', index: null, issn: '0036-8075' };
    expect(get(valueText)('series', series)).toBe('Science (ISSN 0036-8075)');
    const why = get(reasonText);
    expect(why(issue, 'missing')).toBe('The document does not give this information.');
    expect(why(book, 'missing')).toBe('No source has this information.');
    expect(why(issue, 'order')).toContain('do not follow');
    // Neither the name of the file nor its first page has to be named as a source.
    const read = [{ field: 'number' as const, sources: ['file_name', 'first_page', 'zdb'] }];
    expect(takenFrom(read)).toEqual([{ source: 'zdb', fields: ['number'] }]);
  });
});

describe('the values to check', () => {
  it('are those of the book, in the form of the choices', () => {
    expect(currentValue(book, 'series')).toEqual({ name: 'Dune', index: 1 });
    expect(currentValue(book, 'pubdate')).toBe('1965-08-01');
    expect(currentValue(book, 'isbn')).toBe('9782070360024');
    for (const field of ['publisher', 'languages', 'roles'] as const) {
      expect(currentValue(book, field)).toBeNull();
    }
    expect(sameValue({ name: 'Dune', index: 1 }, { index: 1, name: 'Dune' })).toBe(true);
    expect(sameValue(['A', 'B'], ['B', 'A'])).toBe(false);
  });

  it('are named with where they come from', () => {
    const taken = takenFrom([
      { field: 'series', sources: ['grand_comics', 'bnf'] },
      { field: 'title', sources: ['file'] },
      { field: 'tags', sources: ['bnf'] },
      { field: 'tags', sources: ['bnf'] },
    ]);
    expect(taken).toEqual([
      { source: 'grand_comics', fields: ['series'] },
      { source: 'bnf', fields: ['series', 'tags'] },
    ]);
  });

  it('only change what is different', () => {
    const edit = (...values: [CheckedField, FieldValue][]) => editFor(book, new Map(values));
    expect(edit(['title', 'Dune'], ['publisher', null], ['record', null])).toEqual({});
    expect(edit(['series', { name: 'Cycle', index: null }], ['publisher', 'Chilton'])).toEqual({
      series: 'Cycle',
      publisher: 'Chilton',
    });
    expect(edit(['series', null], ['pubdate', null], ['authors', []])).toEqual({
      series: '',
      pubdate: '',
      authors: [],
    });
    // The other identifiers stay.
    expect(edit(['isbn', '9782072376429'])).toEqual({
      identifiers: [
        { type: 'goodreads', val: '1' },
        { type: 'isbn', val: '9782072376429' },
      ],
    });
  });

  it('are shown in the language of the user', () => {
    locale.set('en');
    const text = get(valueText);
    expect(text('pubdate', '1965-08-01')).toBe('August 1, 1965');
    expect(text('series', { name: 'Dune', index: 1 })).toBe('Dune #1');
    expect(text('publisher', null)).toBe('nothing');
    expect(text('roles', { artist: ['Moebius'], writer: ['A', 'B'] })).toBe(
      'Writing: A, B · Art: Moebius',
    );
    expect(get(sourceNames)(['bnf', 'file'])).toBe(
      'Bibliothèque nationale de France, file of the document',
    );
  });
});
