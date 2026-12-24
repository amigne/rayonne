/** How books look on a shelf. */
import type { Book } from './books.svelte';

/** For books whose cover says nothing. */
const plain = ['#6d4c41', '#455a64', '#5d4037', '#37474f', '#4e342e', '#263238', '#795548'];

/** Colour of a spine: always the same for a book. */
function color(book: Book): string {
  return book.cover_color ?? plain[parseInt(book.id.slice(-6), 16) % plain.length];
}

/** Black or white, whichever is easier to read on `#rrggbb`. The contrast is at
 * least 4.5, as accessibility asks. */
export function inkOn(background: string): string {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const value = parseInt(background.slice(at, at + 2), 16) / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  });
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return luminance > 0.179 ? '#000000' : '#ffffff';
}

/** Room for a book on a shelf, on average, in pixels. */
export const SPINE = 40;
/** Below this, a title cannot be read nor a book touched. */
export const THINNEST = 24;
const THICKEST = 64;
const UNKNOWN = 34;

export function spine(book: Book): { color: string; ink: string; width: number; height: number } {
  const background = color(book);
  const width = book.pages ? 16 + book.pages * 0.07 : UNKNOWN;
  // Comics are taller than novels.
  const height = book.formats.some((f) => f === 'CBZ' || f === 'CBR') ? 240 : 212;
  return {
    color: background,
    ink: inkOn(background),
    width: Math.round(Math.min(Math.max(width, THINNEST), THICKEST)),
    height,
  };
}
