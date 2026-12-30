// What was on screen, kept in the browser to be found again when the page is reloaded: all of
// it for this tab, and only the libraries for a later visit.

import { browse, noFilters, place, type Filters, type Place } from './browse.svelte';

/** Libraries, and the catalogue they come from: see `browse`. */
export interface Choice {
  libraries: string[];
  catalogue: string;
}

interface KeptPlace extends Place {
  /** The book at this place, if it was known. */
  book?: string;
}

interface Kept extends Choice {
  user: string;
}
interface KeptTab extends Kept {
  query: string;
  filters: Filters;
  place: KeptPlace | null;
}

const LAST = 'rayonne_last_libraries';
const TAB = 'rayonne_tab';

/** The account whose choices are kept, or '' to keep nothing. */
let owner = '';
/** What to show once the libraries are known: some may no longer be there. */
let recalled: Choice | null = null;
/** The book to look for near the place that is found again. */
let sought = '';

/** What this account left there. There may be no storage, or something else in it. */
function read<T extends Kept>(storage: () => Storage, key: string): T | null {
  try {
    const kept = JSON.parse(storage().getItem(key) ?? 'null') as T | null;
    return kept?.user === owner && Array.isArray(kept.libraries) ? kept : null;
  } catch {
    return null;
  }
}
function write(storage: () => Storage, key: string, kept: Kept): void {
  try {
    storage().setItem(key, JSON.stringify(kept));
  } catch {
    // The page starts from the first library next time.
  }
}
function remove(storage: () => Storage, key: string): void {
  try {
    storage().removeItem(key);
  } catch {
    // Nothing was kept either.
  }
}
const tab = () => sessionStorage;
const device = () => localStorage;

/** Another version may have kept them: only what has the right form is taken. */
function sound(kept: Partial<Filters> | undefined): Filters {
  const filters = noFilters();
  for (const [name, usual] of Object.entries(filters)) {
    const value: unknown = kept?.[name as keyof Filters];
    if (typeof value === typeof usual && Array.isArray(value) === Array.isArray(usual)) {
      Object.assign(filters, { [name]: value });
    }
  }
  return filters;
}

/** Finds again what this account had on screen. */
export function recall(user: string): void {
  owner = user;
  const kept = read<KeptTab>(tab, TAB);
  recalled = kept ?? read<Kept>(device, LAST);
  if (!kept) return;
  browse.query = typeof kept.query === 'string' ? kept.query : '';
  browse.filters = sound(kept.filters);
  const { index, offset, page, book } = kept.place ?? {};
  if (![index, offset, page].every(Number.isFinite)) return;
  place.current = { index: index!, offset: offset!, page: page! };
  sought = book ?? '';
}

/** The libraries that `recall` found, until they are shown. */
export const recalledChoice = (): Choice | null => recalled;
export function choiceShown(): void {
  recalled = null;
}

/** The book to look for, once. */
export function takeSought(): string {
  const book = sought;
  sought = '';
  return book;
}

/** Keeps the libraries for the next visit. */
export function keepChoice({ libraries, catalogue }: Choice): void {
  if (owner) write(device, LAST, { user: owner, libraries, catalogue } as Kept);
}

/** Keeps what is on screen for this tab. `book` is the one at the current place. */
export function keepTab(book: string | undefined): void {
  if (!owner) return;
  const { libraries, catalogue, query, filters } = browse;
  const at = place.current && { ...place.current, book: book ?? (sought || undefined) };
  const kept: KeptTab = { user: owner, libraries, catalogue, query, filters, place: at };
  write(tab, TAB, kept);
}

/** Forgets what this tab had on screen, for good: the page is about to be left. */
export function forgetTab(): void {
  owner = sought = '';
  recalled = null;
  remove(tab, TAB);
}

/** Forgets everything, when signing out. */
export function forgetKept(): void {
  forgetTab();
  remove(device, LAST);
}
