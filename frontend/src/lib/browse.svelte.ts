/** What the library shows. It lives here to be found again after reading a book. */

import type { Suggestions } from './api';
import type { Frequency } from './issues';
import { covers } from './covers';
import { INERTIA } from './glide';

export type ViewMode = 'list' | 'grid' | 'shelves' | 'carousel';
export type Status = 'unread' | 'reading' | 'read';

/** What a document is. */
export const types = ['book', 'comic', 'manga', 'newspaper', 'magazine'] as const;
export type DocumentType = (typeof types)[number];
/** Told with drawings. Manga are comics for all but the direction of reading. */
export const isComic = (type: string): boolean => type === 'comic' || type === 'manga';

export const sorts = [
  'title',
  'author',
  'series',
  'publisher',
  'published',
  'added',
  'pages',
  'rating',
  'status',
] as const;
export type Sort = (typeof sorts)[number];

/** Columns of the list, next to the title. */
export const columns = [
  'type',
  'author',
  'series',
  'tags',
  'publisher',
  'published',
  'language',
  'format',
  'pages',
  'rating',
  'status',
  'added',
  'library',
] as const;
export type Column = (typeof columns)[number];

/** Width of the covers in the grid, in pixels. */
export const COVER_SIZES = { min: 80, max: 300 };

/** Books must meet every criterion that is set, with any of its values. */
export interface Filters {
  type: DocumentType[];
  author: string[];
  series: string[];
  /** Names of newspapers and magazines, and how often they come out. */
  publication: string[];
  frequency: Frequency[];
  tag: string[];
  publisher: string[];
  language: string[];
  format: string[];
  status: Status[];
  /** Lowest rating, or '' for any. */
  rating: string;
  /** First and last days, as YYYY-MM-DD, or ''. */
  from: string;
  to: string;
  /** The same, for when it was published. */
  published_from: string;
  published_to: string;
  /** Only those with doubtful values. */
  to_check: boolean;
}

export function noFilters(): Filters {
  return {
    type: [],
    author: [],
    series: [],
    publication: [],
    frequency: [],
    tag: [],
    publisher: [],
    language: [],
    format: [],
    status: [],
    rating: '',
    from: '',
    to: '',
    published_from: '',
    published_to: '',
    to_check: false,
  };
}

export interface Library {
  id: string;
  name: string;
  role: string;
}

/** Libraries that the user browses together. */
export interface Catalogue {
  id: string;
  name: string;
  libraries: string[];
}

const initial = () => ({
  /** The libraries on screen, in the order of the user's list. */
  libraries: [] as string[],
  /** The saved catalogue they come from, 'all', or '' for neither. */
  catalogue: '',
  query: '',
  filters: noFilters(),
  sort: 'title' as Sort,
  descending: false,
  mode: 'grid' as ViewMode,
  /** The library is only shown if there are several. */
  columns: ['author', 'series', 'rating', 'status', 'added', 'library'] as Column[],
  coverSize: 150,
  /** How long the carousel goes on after a throw. */
  inertia: INERTIA.usual,
  /** The display that the server knows, or '' until it is asked. */
  savedDisplay: '',
  /** The latest suggestions, to show them at once when coming back. */
  recommended: null as Suggestions | null,
});

export const browse = $state(initial());

/** How the user displays books, found again at the next visit. */
export interface Display {
  mode: ViewMode;
  sort: Sort;
  order: 'asc' | 'desc';
  columns: Column[];
  cover_size: number;
  /** Missing from what was saved before it existed. */
  inertia?: number;
}

export function currentDisplay(): Display {
  return {
    mode: browse.mode,
    sort: browse.sort,
    order: browse.descending ? 'desc' : 'asc',
    columns: columns.filter((column) => browse.columns.includes(column)),
    cover_size: browse.coverSize,
    inertia: browse.inertia,
  };
}

/** Shows books as the user last did, if they ever did. */
export function restoreDisplay(display: Display | null): void {
  if (display) {
    const { mode, sort, order, columns, cover_size, inertia } = display;
    Object.assign(browse, {
      mode,
      sort,
      descending: order === 'desc',
      columns,
      coverSize: cover_size,
      inertia: inertia ?? INERTIA.usual,
    });
  }
  browse.savedDisplay = JSON.stringify(currentDisplay());
}

/** Sorts in the direction that is most likely wanted. */
export function sortBy(sort: Sort): void {
  browse.sort = sort;
  // The latest books and the best ones are what one looks for.
  browse.descending = sort === 'added' || sort === 'rating' || sort === 'published';
}

/** A saved way of showing books. */
export interface View {
  id: string;
  name: string;
  settings: ViewSettings;
}
export interface ViewSettings {
  mode: ViewMode;
  sort: Sort;
  order: 'asc' | 'desc';
  filters: Filters;
}

export function currentView(): ViewSettings {
  return {
    mode: browse.mode,
    sort: browse.sort,
    order: browse.descending ? 'desc' : 'asc',
    filters: $state.snapshot(browse.filters),
  };
}

export function showView({ mode, sort, order, filters }: ViewSettings): void {
  Object.assign(browse, {
    mode,
    sort,
    descending: order === 'desc',
    filters: structuredClone(filters),
  });
}

export function sameView(a: ViewSettings, b: ViewSettings): boolean {
  const text = ({ mode, sort, order, filters }: ViewSettings) =>
    JSON.stringify([
      mode,
      sort,
      order,
      Object.entries(filters).sort(([x], [y]) => (x < y ? -1 : 1)),
    ]);
  return text(a) === text(b);
}

/** The first book on screen, and how far the list and the page are scrolled. */
export interface Place {
  index: number;
  offset: number;
  page: number;
}
/** Not a state: it changes all the time while scrolling. */
export const place: { current: Place | null } = { current: null };

/** Starts anew, for another user. */
export function forgetBrowsing(): void {
  Object.assign(browse, initial());
  place.current = null;
  covers.clear();
}

/** Midnight at the start of a day, `later` days after, where the user is. */
function midnight(day: string, later = 0): string {
  const [year, month, date] = day.split('-').map(Number);
  return new Date(year, month - 1, date + later).toISOString();
}

/** The issues of a publication, in their order. */
export function choosePublications(names: string[]): void {
  if (names.length && !browse.filters.publication.length && browse.sort === 'title') {
    sortBy('series');
  }
  browse.filters.publication = names;
}

/** The day after, everywhere. */
function nextDay(day: string): string {
  return new Date(Date.parse(day) + 86_400_000).toISOString().slice(0, 10);
}

export function filterParams(filters: Filters): [string, string][] {
  const { rating, from, to, published_from, published_to, to_check, ...lists } = filters;
  const params = Object.entries(lists).flatMap(([name, values]) =>
    values.map((value): [string, string] => [name, value]),
  );
  if (rating) params.push(['rating', rating]);
  if (from) params.push(['added_from', midnight(from)]);
  if (to) params.push(['added_before', midnight(to, 1)]);
  if (published_from) params.push(['published_from', published_from]);
  if (published_to) params.push(['published_before', nextDay(published_to)]);
  if (to_check) params.push(['to_check', 'true']);
  return params;
}

/** How many criteria are set. */
export function countFilters(filters: Filters): number {
  return Object.values(filters).filter((value) => value === true || (value && value.length > 0))
    .length;
}
