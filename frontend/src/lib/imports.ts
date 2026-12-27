/** What an import from Calibre shows of its progress. */
import type { ImportView } from './api';

/** The number, with its unit in the words of this language. */
function measured(value: number, unit: string, locale: string, digits = 0): string {
  return new Intl.NumberFormat(locale, {
    style: 'unit',
    unit,
    unitDisplay: unit.endsWith('byte') ? 'short' : 'long',
    maximumFractionDigits: digits,
  }).format(value);
}

export function size(bytes: number, locale: string): string {
  return bytes >= 1e9
    ? measured(bytes / 1e9, 'gigabyte', locale, 1)
    : measured(bytes / 1e6, 'megabyte', locale, bytes < 1e7 ? 1 : 0);
}

/** Not more precise than what is known. */
export function duration(seconds: number, locale: string): string {
  const minutes = Math.max(1, Math.round(seconds / 60));
  if (minutes < 90) return measured(minutes, 'minute', locale);
  if (minutes < 48 * 60) return measured(Math.round(minutes / 60), 'hour', locale);
  return measured(Math.round(minutes / 60 / 24), 'day', locale);
}

/** Sizes tell more than numbers of books, which can be large or small. */
export function percent(view: ImportView): number {
  const { done, total } = view.bytes.total ? view.bytes : view.books;
  return total ? Math.min(100, Math.floor((100 * done) / total)) : 0;
}

export function isInProgress(view: ImportView | null): boolean {
  return view?.state === 'running' || view?.state === 'needs_access';
}

// The result of an import is shown until someone has read it, on this device.
const READ = 'rayonne.import_read';

export function isRead(view: ImportView): boolean {
  return localStorage.getItem(READ)?.split(' ').includes(view.id) ?? false;
}

export function markRead(view: ImportView): void {
  const read = (localStorage.getItem(READ) ?? '').split(' ').filter(Boolean);
  localStorage.setItem(READ, [...read, view.id].slice(-20).join(' '));
}
