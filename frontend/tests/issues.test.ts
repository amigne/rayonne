import { get } from 'svelte/store';
import { afterEach, expect, it } from 'vitest';
import { byline, cardTitle, inSeries, issueDate, locale, shownTitle } from '../src/lib/i18n';
import {
  bookDate,
  dateChange,
  dateParts,
  period,
  writeDate,
  type Issue,
  bySection,
} from '../src/lib/issues';

afterEach(() => locale.set('fr'));

const issue: Issue = {
  publication: 'Le Temps',
  frequency: null,
  issn: null,
  number: '12-13',
  date: '2026-03-12',
  edition: 'Lausanne',
  title_built: true,
};
const newspaper = {
  type: 'newspaper',
  title: 'Le Temps, 2026-03-12, #12-13, Lausanne',
  authors: [],
  series: 'Le Temps',
  series_index: 1,
  issue,
} as const;
const book = { ...newspaper, authors: [] as string[] };

it('shows dates as they were given', () => {
  const dates = ['2026-03-12', '2026-W01', '2026-03', '2026'];
  const shown = () => dates.map((date) => get(issueDate)(date));
  expect(shown()).toEqual(['12 mars 2026', 'semaine 1, 2026', 'mars 2026', '2026']);
  locale.set('en');
  expect(shown()).toEqual(['March 12, 2026', 'week 1, 2026', 'March 2026', '2026']);
});

it('reads and writes the parts of dates', () => {
  for (const [kind, date] of [
    ['day', '2026-03-12'],
    ['week', '2026-W01'],
    ['month', '2026-03'],
    ['year', '0987'],
  ] as const) {
    expect(writeDate(kind, dateParts(date))).toBe(date);
  }
  // The rest of the date is known, but not the week.
  expect(writeDate('week', dateParts('2026-03'))).toBe('');
  expect(writeDate('month', dateParts('2026-03-12'))).toBe('2026-03');
  expect(writeDate('year', dateParts(''))).toBe('');
});

it('dates a book that was an issue, or whose day is known', () => {
  // The month of the Thursday, as on the server.
  expect(['2026-W01', '2020-W53', '2026-W09', '2027-W53'].map(bookDate)).toEqual([
    '2026-01',
    '2020-12',
    '2026-02',
    '2028-01',
  ]);
  expect(['2026', '2026-03', '2026-03-12', ''].map(bookDate)).toEqual([
    '2026',
    '2026-03',
    '2026-03-12',
    '',
  ]);
  // Without it, the server takes the first day for the year that it has.
  expect(dateChange('1971-01-01')).toEqual({ pubdate: '1971-01-01', date_precision: 'day' });
  expect(dateChange('1971')).toEqual({ pubdate: '1971' });
  expect(dateChange('')).toEqual({ pubdate: '' });
});

it('calls an issue by what matters most first', () => {
  const title = (change: Partial<typeof book>) => get(shownTitle)({ ...book, ...change });
  expect(title({})).toBe('Le Temps, 12 mars 2026, n°\u00a012-13, Lausanne');
  const magazine = { type: 'magazine' as never };
  expect(title(magazine)).toBe('Le Temps, n°\u00a012-13, 12 mars 2026, Lausanne');
  const weekly = { ...issue, frequency: 'weekly', number: null, edition: null } as const;
  expect(title({ ...magazine, issue: weekly as never })).toBe('Le Temps, 12 mars 2026');
  // One of its own, or that of a document that is no longer an issue.
  expect(title({ issue: { ...issue, title_built: false } as never })).toBe(book.title);
  expect(title({ type: 'book' as never })).toBe(book.title);
});

it('tells the issues of a day from each other on a card', () => {
  expect(get(cardTitle)(book)).toBe('Le Temps, 12 mars 2026, n°\u00a012-13');
  expect(get(byline)(book)).toBe('Lausanne');
  const special = { ...book, title: 'Dinosaures', issue: { ...issue, title_built: false } };
  expect(get(cardTitle)(special)).toBe('Dinosaures');
  expect(get(byline)(special)).toBe('Le Temps, 12 mars 2026, n°\u00a012-13, Lausanne');
  expect(get(byline)({ ...book, authors: ['Unknown'], issue: null })).toBe('');
  expect(get(inSeries)(book)).toBe('Le Temps');
});

it('knows the days of a year and of a month', () => {
  expect(period(2024)).toEqual({ from: '2024-01-01', to: '2024-12-31' });
  expect(period(2024, 2)).toEqual({ from: '2024-02-01', to: '2024-02-29' });
  expect(period(2025, 12)).toEqual({ from: '2025-12-01', to: '2025-12-31' });
});

it('groups articles by section, in their order', () => {
  const article = (title: string, section: string | null) => ({ title, section });
  const all = [
    article('Vote', 'Politics'),
    article('Cup', 'Sport'),
    article('Letter', null),
    article('Budget', 'Politics'),
  ];
  expect(bySection(all).map((a) => a.title)).toEqual(['Letter', 'Vote', 'Budget', 'Cup']);
  expect(bySection([])).toEqual([]);
});
