import { derived } from 'svelte/store';
import type { BookRecord } from './api';
import { issueDate, t, tFor } from './i18n';
import { bookDate, dateChange, isPeriodical } from './issues';
import { languageName } from './languages';
import { modules } from './modules';
import { roles, type Roles } from './people';

/** What can be doubtful in a book. `record` is about the book as a whole. */
export type CheckedField =
  | 'record'
  | 'type'
  | 'title'
  | 'authors'
  | 'roles'
  | 'series'
  | 'number'
  | 'edition'
  | 'publisher'
  | 'pubdate'
  | 'languages'
  | 'isbn'
  | 'comments'
  | 'tags'
  | 'cover';

/**
 * A text, names, names by role, or `{ name, index }` for a series. A publication can also
 * have an `issn`, and another document is `{ book, title }`.
 */
export type FieldValue = unknown;

export interface Doubt {
  field: CheckedField;
  /** Why someone should have a look. */
  reason: string;
  choices: { value: FieldValue; sources: string[] }[];
}

export interface Provenance {
  /** `ai_alone` is what the AI wrote about a document that no source knows. */
  origin: 'file' | 'source' | 'ai' | 'ai_alone' | 'person';
  /** Identifiers of the sources. */
  sources: string[];
  at: string;
  confirmed: boolean;
  /** If the AI chose the value: those between which it did. */
  among: Doubt['choices'] | null;
}

/** What the server did by itself to complete a book. */
export interface Completion {
  state: 'waiting' | 'done' | 'left' | 'failed' | 'undoing' | 'undone' | null;
  can_undo: boolean;
  doubts: Doubt[];
  origins: Partial<Record<CheckedField, Provenance>>;
  /** Page of the book in each source that knows it. */
  pages: Record<string, string>;
}

export interface CompletionRun {
  id: string;
  kind: 'import' | 'books';
  started_at: string;
  books: number;
  waiting: number;
  changed: number;
  undoable: number;
  undoing: number;
}

export interface CompletionState {
  enabled: boolean;
  /** Null if the administrator did not set one up. */
  ai: {
    model: string;
    server: string;
    enabled: boolean;
    /** Whether it writes about the books that no source knows. */
    unknown: boolean;
    /** For a book that it is asked about. */
    tokens: number;
    dollars: number | null;
    measured: boolean;
    /** What the monthly limits still allow, if there are any. */
    left: number | null;
  } | null;
  waiting: number;
  /** At most, for a source with a limit. */
  comics_in_a_day: number | null;
  sources: { id: string; name: string; server: string }[];
  /** Those asked about newspapers and magazines. */
  periodical_sources: { id: string; name: string; server: string }[];
  runs: CompletionRun[];
}

/** Also those that are no longer in use: they still have to be named. */
const SOURCES: Record<string, string> = {
  bnf: 'Bibliothèque nationale de France',
  dnb: 'Deutsche Nationalbibliothek',
  bne: 'Biblioteca Nacional de España',
  open_library: 'Open Library',
  google_books: 'Google Books',
  grand_comics: 'Grand Comics Database',
  zdb: 'Zeitschriftendatenbank',
  wikidata: 'Wikidata',
};

/** Where in the document itself a value was read. */
const PLACES: Record<string, string> = {
  file: 'check_from_file',
  file_name: 'check_from_name',
  title: 'check_from_title',
  metadata: 'check_from_metadata',
  first_page: 'check_from_page',
};

interface License {
  name: string;
  /** Null if it has no page. */
  url: string | null;
}

/** Of the sources that ask to be named with it. */
const LICENSES: Record<string, License | undefined> = {
  grand_comics: { name: 'CC BY-SA 4.0', url: 'https://creativecommons.org/licenses/by-sa/4.0/' },
};

/** Those above, and what the source modules ask to show. */
export const licenses = derived(modules, ($modules) => {
  const all = { ...LICENSES };
  for (const [id, module] of Object.entries($modules)) {
    if (module?.attribution)
      all[id] = { name: module.attribution.text, url: module.attribution.url };
  }
  return all;
});

/** Names of sources, or of the file. */
export const sourceNames = derived([t, modules], ([$t, $modules]) => (sources: string[]) => {
  const name = (id: string) => SOURCES[id] ?? $modules[id]?.name ?? id;
  return sources.map((id) => (PLACES[id] ? $t(PLACES[id]) : name(id))).join(', ');
});

/** The label of each field, as elsewhere on the page of a book. */
export const FIELD_LABELS: Record<CheckedField, string> = {
  record: 'check_record',
  type: 'type',
  title: 'book_title',
  authors: 'authors',
  roles: 'src_roles',
  series: 'series',
  number: 'issue_number',
  edition: 'issue_edition',
  publisher: 'publisher',
  pubdate: 'published',
  languages: 'languages',
  isbn: 'isbn',
  comments: 'comments',
  tags: 'tags',
  cover: 'src_cover',
};

export const fieldLabel = derived(
  tFor,
  ($tFor) => (book: BookRecord, field: CheckedField) => $tFor(FIELD_LABELS[field], book.type),
);

/** What a source module can give, by the names of its contract. */
const MODULE_FIELDS: Record<string, CheckedField | undefined> = {
  title: 'title',
  authors: 'authors',
  summary: 'comments',
  tags: 'tags',
  series: 'series',
  publisher: 'publisher',
  published: 'pubdate',
  language: 'languages',
  isbn: 'isbn',
  cover: 'cover',
};

export const fieldNames = derived(t, ($t) => (fields: string[]) => {
  const known = fields.flatMap((field) => MODULE_FIELDS[field] ?? []);
  return known.map((field) => $t(FIELD_LABELS[field])).join(', ');
});

/** Why someone should look at a value. */
export const reasonText = derived(t, ($t) => (book: BookRecord, reason: string): string => {
  const own = `check_reason_issue_${reason}`;
  const text = isPeriodical(book.type) ? $t(own) : own;
  return text === own ? $t(`check_reason_${reason}`) : text;
});

/** The value that a book has, in the form of the choices. */
export function currentValue(book: BookRecord, field: CheckedField): FieldValue {
  switch (field) {
    case 'record':
    case 'cover':
      return null;
    case 'series':
      if (!book.series) return null;
      return isPeriodical(book.type)
        ? { name: book.series, index: null, issn: book.issue.issn }
        : { name: book.series, index: book.series_index };
    case 'number':
    case 'edition':
      return book.issue[field];
    case 'pubdate':
      if (isPeriodical(book.type)) return book.issue.date;
      return book.pubdate ? bookDate(book.pubdate) : null;
    case 'isbn':
      return book.isbn || (book.identifiers.find(({ type }) => type === 'isbn')?.val ?? null);
    case 'roles':
      return Object.keys(book.roles).length ? book.roles : null;
    case 'authors':
    case 'languages':
    case 'tags':
      return book[field].length ? book[field] : null;
    default:
      return book[field] || null;
  }
}

/** Whether two values are the same, whatever the order of the keys. Null is the same as nothing. */
export function sameValue(a: FieldValue, b: FieldValue): boolean {
  const text = (value: FieldValue): string =>
    JSON.stringify(value, (_, inner: unknown) =>
      inner && typeof inner === 'object' && !Array.isArray(inner)
        ? Object.fromEntries(
            Object.entries(inner)
              .filter(([, part]) => part !== null)
              .sort(([x], [y]) => (x < y ? -1 : 1)),
          )
        : inner,
    );
  return text(a) === text(b);
}

/** A value, to be read. */
export const valueText = derived(
  [t, languageName, issueDate],
  ([$t, $languageName, $issueDate]) =>
    (field: CheckedField, value: FieldValue): string => {
      if (!value) return $t('src_empty');
      switch (field) {
        case 'record':
          return (value as { title: string }).title;
        case 'type':
          return $t(`type_${value as string}`);
        case 'pubdate':
          return $issueDate(value as string);
        case 'languages':
          return (value as string[]).map($languageName).join(', ');
        case 'authors':
        case 'tags':
          return (value as string[]).join(', ');
        case 'series': {
          const { name, index, issn } = value as {
            name: string;
            index: number | null;
            issn?: string | null;
          };
          if (issn) return `${name} (ISSN ${issn})`;
          return index === null ? name : `${name} #${index}`;
        }
        case 'roles': {
          const people = value as Partial<Roles>;
          return roles
            .filter((role) => people[role]?.length)
            .map((role) => `${$t(`role_${role}`)}${$t('colon')} ${people[role]!.join(', ')}`)
            .join(' · ');
        }
        default:
          return String(value);
      }
    },
);

/** Values taken from a source as they are, for the server to name it. */
export interface Taken {
  source: string;
  url?: string;
  fields: CheckedField[];
}

/** Puts together what was taken from each source. */
export function takenFrom(values: { field: CheckedField; sources: string[] }[]): Taken[] {
  const all: Taken[] = [];
  for (const { field, sources } of values) {
    for (const source of sources.filter((id) => !PLACES[id])) {
      const known = all.find((taken) => taken.source === source);
      if (!known) all.push({ source, fields: [field] });
      else if (!known.fields.includes(field)) known.fields.push(field);
    }
  }
  return all;
}

/** What to change in a book for it to have these values. */
export function editFor(
  book: BookRecord,
  values: Map<CheckedField, FieldValue>,
): Record<string, unknown> {
  const edit: Record<string, unknown> = {};
  const issue: Record<string, unknown> = {};
  for (const [field, value] of values) {
    if (field === 'record' || sameValue(value, currentValue(book, field))) continue;
    if (field === 'series') {
      const { name, index, issn } = (value ?? { name: '' }) as {
        name: string;
        index?: number | null;
        issn?: string | null;
      };
      edit.series = name;
      if (issn) issue.issn = issn;
      if (name && typeof index === 'number') edit.series_index = index;
    } else if (field === 'number' || field === 'edition') {
      issue[field] = value ?? '';
    } else if (field === 'pubdate' && isPeriodical(book.type)) {
      issue.date = value ?? '';
    } else if (field === 'pubdate') {
      Object.assign(edit, dateChange((value as string | null) ?? ''));
    } else if (field === 'isbn') {
      const others = book.identifiers.filter(({ type }) => type !== 'isbn');
      edit.identifiers = value ? [...others, { type: 'isbn', val: value }] : others;
    } else {
      edit[field] = value ?? (['authors', 'languages', 'tags'].includes(field) ? [] : '');
    }
  }
  if (Object.keys(issue).length) edit.issue = issue;
  return edit;
}
