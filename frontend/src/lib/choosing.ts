/** Choosing several books with the mouse, as in a file manager. */

/** Most books that the server changes at once. */
export const MAX_CHOSEN = 5000;

const isMac = /Mac|iPhone|iPad/.test(navigator.platform);
/** The key that adds to what is chosen. On a Mac, Ctrl and a click open a menu. */
export const adds = (e: MouseEvent | KeyboardEvent): boolean => (isMac ? e.metaKey : e.ctrlKey);

export interface Point {
  x: number;
  y: number;
}

/** How books are laid out in the list, in pixels. */
export interface Tiles {
  perLine: number;
  /** Width of the list, height of a line, and the space around books. */
  width: number;
  line: number;
  gap: number;
  total: number;
}

/** Lines and columns of books, the last ones included. */
export interface Area {
  lines: [number, number];
  columns: [number, number];
}

/** What a rectangle between two points of the list touches, if it does. */
export function touched(a: Point, b: Point, tiles: Tiles): Area | null {
  const { perLine, width, line, gap, total } = tiles;
  const across = (from: number, to: number, size: number, count: number): [number, number] => [
    Math.max(0, Math.floor((Math.min(from, to) + gap) / (size + gap))),
    Math.min(count - 1, Math.ceil((Math.max(from, to) + 1) / (size + gap)) - 1),
  ];
  const lines = across(a.y, b.y, line, Math.ceil(total / perLine));
  const card = (width - gap * (perLine - 1)) / perLine;
  const columns = across(a.x, b.x, card, perLine);
  return lines[0] <= lines[1] && columns[0] <= columns[1] ? { lines, columns } : null;
}

/** Whether a book, by its place in the list, is in an area. */
export function isIn(area: Area, index: number, perLine: number): boolean {
  const [line, column] = [Math.floor(index / perLine), index % perLine];
  const { lines, columns } = area;
  return line >= lines[0] && line <= lines[1] && column >= columns[0] && column <= columns[1];
}

/** The book that the pointer would carry: in a line, only its cover and its title do. */
export function held(e: PointerEvent): string | null {
  const place = e.target instanceof Element && e.target.closest<HTMLElement>('[data-carry]');
  if (!place) return null;
  if (place.matches('.name')) {
    const over = [...place.querySelectorAll('.cover, [data-book]')].some((part) => {
      const { left, right, top, bottom } = part.getBoundingClientRect();
      return e.clientX >= left && e.clientX <= right && e.clientY >= top && e.clientY <= bottom;
    });
    if (!over) return null;
  }
  return place.dataset.carry ?? null;
}

/** The end of a gesture is not a click on what is there. */
export function swallowClick(): void {
  const stop = (e: MouseEvent) => {
    e.stopPropagation();
    e.preventDefault();
  };
  window.addEventListener('click', stop, { capture: true, once: true });
  setTimeout(() => window.removeEventListener('click', stop, { capture: true }));
}
