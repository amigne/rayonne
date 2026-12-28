/** Where a book goes when it is taken off its shelf. */

export interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** Height of a cover, in pixels: more than a spine, and it is recognisable. */
const COVER = 264;
/** Between the cover and what it must not touch. */
const MARGIN = 8;

/** Keeps a segment of this length inside others, as close as possible to its middle. */
function inside(middle: number, length: number, start: number, end: number): number {
  const half = length / 2;
  return Math.max(start + half, Math.min(middle, end - half));
}

/** The cover of a book, in front of its place but entirely in the room there is. */
export function coverBox(spine: Box, room: Box): Box {
  const height = Math.min(COVER, room.height - 2 * MARGIN, 1.5 * (room.width - 2 * MARGIN));
  const width = height / 1.5;
  const x = inside(
    spine.left + spine.width / 2,
    width,
    room.left + MARGIN,
    room.left + room.width - MARGIN,
  );
  const y = inside(
    spine.top + spine.height / 2,
    height,
    room.top + MARGIN,
    room.top + room.height - MARGIN,
  );
  return { left: x - width / 2, top: y - height / 2, width, height };
}
