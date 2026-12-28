/** Issues of newspapers and magazines, and when they came out. */

import type { DocumentType } from './browse.svelte';

/** Types that come out regularly, which are also looked for together. */
export const periodicals: DocumentType[] = ['newspaper', 'magazine'];

export const frequencies = ['daily', 'weekly', 'monthly', 'other'] as const;
export type Frequency = (typeof frequencies)[number];

export interface Issue {
  publication: string | null;
  /** That of all the issues of the publication. */
  frequency: Frequency | null;
  issn: string | null;
  number: string | null;
  /** YYYY-MM-DD, YYYY-Www, YYYY-MM or YYYY: only what is known. */
  date: string | null;
  edition: string | null;
  /** It has no title of its own. */
  title_built: boolean;
}

/** Articles section by section, as each one first comes. Those without one are first. */
export function bySection<T extends { section: string | null }>(articles: T[]): T[] {
  const sections = [null, ...new Set(articles.map((a) => a.section).filter((s) => s !== null))];
  return sections.flatMap((section) => articles.filter((a) => a.section === section));
}

export const isPeriodical = (type: DocumentType): boolean => periodicals.includes(type);

/** What a date tells. */
export type DateKind = 'day' | 'week' | 'month' | 'year';

/** The dates that a publication can have, the usual one first. */
export function dateKinds(frequency: Frequency | null): DateKind[] {
  switch (frequency) {
    case 'daily':
      return ['day'];
    case 'weekly':
      return ['week', 'day'];
    case 'monthly':
      return ['month', 'day'];
    default:
      return ['day', 'week', 'month', 'year'];
  }
}

export function dateKind(date: string): DateKind {
  if (date.includes('W')) return 'week';
  return date.length > 7 ? 'day' : date.length > 4 ? 'month' : 'year';
}

/** The parts of a date that are typed. */
export interface DateParts {
  /** YYYY-MM-DD */
  day: string;
  week: number | null;
  month: number | null;
  year: number | null;
}

export function dateParts(date: string): DateParts {
  const kind = date && dateKind(date);
  const rest = date.slice(5);
  return {
    day: kind === 'day' ? date : '',
    week: kind === 'week' ? Number(rest.slice(1)) : null,
    month: kind === 'month' || kind === 'day' ? Number(rest.slice(0, 2)) : null,
    year: date ? Number(date.slice(0, 4)) : null,
  };
}

/** A date as the server takes it, or '' while a part is missing. */
export function writeDate(kind: DateKind, { day, week, month, year }: DateParts): string {
  if (kind === 'day') return day;
  if (!year) return '';
  const start = `${year}`.padStart(4, '0');
  if (kind === 'year') return start;
  const part = kind === 'week' ? week : month;
  return part ? `${start}-${kind === 'week' ? 'W' : ''}${`${part}`.padStart(2, '0')}` : '';
}

/** The order in which an issue is told from the others. */
export function dateFirst(type: DocumentType, frequency: Frequency | null): boolean {
  return type === 'newspaper' || frequency === 'weekly';
}

/** First and last days of a year, or of one of its months. */
export function period(year: number, month?: number): { from: string; to: string } {
  const day = (date: Date) => date.toISOString().slice(0, 10);
  const start = new Date(0);
  start.setUTCFullYear(year, month ? month - 1 : 0, 1);
  const end = new Date(0);
  // The day before the next one starts.
  end.setUTCFullYear(month ? year : year + 1, month ?? 0, 0);
  return { from: day(start), to: day(end) };
}
