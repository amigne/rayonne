/** How books look on a shelf. */
import type { Book } from './books.svelte';

/** For books whose cover says nothing. */
const plain = ['#6d4c41', '#455a64', '#5d4037', '#37474f', '#4e342e', '#263238', '#795548'];

/** The colour of a book without a cover: always the same. */
export function plainColor(id: string): string {
  return plain[parseInt(id.slice(-6), 16) % plain.length];
}

/** Colour of a spine. */
function color(book: Book): string {
  return (book.has_cover && book.cover_color) || plainColor(book.id);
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

/** Room of the title on a cover that is made, in hundredths of the width of the cover. */
const TITLE_WIDTH = 82;
const TITLE_HEIGHT = 88;
const TITLE_SIZES = [13, 11.5, 10, 9, 8, 7, 6];

/**
 * Size of a title on a cover that is made, in hundredths of its width, and the number of
 * lines that fit: the largest size where nothing is cut, not even a word.
 */
export function titleFit(title: string): { size: number; lines: number } {
  const words = title
    .split(/\s+/)
    // Letters such as those of Chinese are wider, and lines can end after each.
    .flatMap((word) => word.match(/[\u2e80-\uffff]|[^\u2e80-\uffff]+/g) ?? [''])
    .map((word) => (word > '\u2e80' ? 1 : [...word].length * 0.68));
  const fits = (size: number) => {
    const width = TITLE_WIDTH / size;
    let lines = 1;
    let used = 0;
    for (const word of words) {
      if (word > width) return false;
      const wanted = used ? used + (word === 1 ? 0 : 0.35) + word : word;
      if (wanted > width) lines += 1;
      used = wanted > width ? word : wanted;
    }
    return lines * size * 1.2 <= TITLE_HEIGHT;
  };
  const size = TITLE_SIZES.find(fits) ?? TITLE_SIZES[TITLE_SIZES.length - 1];
  return { size, lines: Math.floor(TITLE_HEIGHT / (size * 1.2)) };
}
