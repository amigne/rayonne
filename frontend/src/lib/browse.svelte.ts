/** What the library shows. It lives here to be found again after reading a book. */

export type ViewMode = 'list' | 'grid' | 'shelves' | 'carousel';
export type Status = 'unread' | 'reading' | 'read';
export type Sort = 'title' | 'author' | 'series' | 'publisher' | 'added' | 'rating' | 'status';

export const sorts: Sort[] = ['title', 'author', 'series', 'publisher', 'added', 'rating', 'status'];

/** Books must meet every criterion that is set, with any of its values. */
export interface Filters {
  author: string[];
  series: string[];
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
}

export function noFilters(): Filters {
  return {
    author: [],
    series: [],
    tag: [],
    publisher: [],
    language: [],
    format: [],
    status: [],
    rating: '',
    from: '',
    to: '',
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
  showFilters: false,
  sort: 'title' as Sort,
  descending: false,
  mode: 'grid' as ViewMode,
  /** Suggestions, and the library they are for. */
  recommended: { library: '', books: [] as any[] },
});

export const browse = $state(initial());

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
    JSON.stringify([mode, sort, order, Object.entries(filters).sort(([x], [y]) => (x < y ? -1 : 1))]);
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
}

/** Midnight at the start of a day, `later` days after, where the user is. */
function midnight(day: string, later = 0): string {
  const [year, month, date] = day.split('-').map(Number);
  return new Date(year, month - 1, date + later).toISOString();
}

export function filterParams(filters: Filters): [string, string][] {
  const { rating, from, to, ...lists } = filters;
  const params = Object.entries(lists).flatMap(([name, values]) =>
    values.map((value): [string, string] => [name, value]),
  );
  if (rating) params.push(['rating', rating]);
  if (from) params.push(['added_from', midnight(from)]);
  if (to) params.push(['added_before', midnight(to, 1)]);
  return params;
}

/** How many criteria are set. */
export function countFilters(filters: Filters): number {
  return Object.values(filters).filter((value) => value.length > 0).length;
}
