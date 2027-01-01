/** What the reader does with each format of file. */

/** Formats for Kindle: the server makes an EPUB from them, only to read them. */
export const KINDLE = ['AZW3', 'AZW', 'MOBI', 'PRC'];

/** The part of the reader that shows a format, or nothing if none does. */
export function readerOf(format: string): 'epub' | 'pdf' | 'comic' | undefined {
  const name = format.toUpperCase();
  if (name === 'EPUB' || KINDLE.includes(name)) return 'epub';
  if (name === 'PDF') return 'pdf';
  return name === 'CBZ' || name === 'CBR' ? 'comic' : undefined;
}
