/** A movement that starts at the speed of a throw, slows down and stops on a cover. */
export interface Glide {
  from: number;
  to: number;
  /** In milliseconds. */
  duration: number;
}

/** From no inertia to the longest. */
export const INERTIA = { min: 0, max: 100, usual: 50 };

/** How long the longest inertia lasts, in milliseconds. */
const LONGEST = 4000;
/** Slower than this, in pixels per millisecond, it is not a throw. */
const THROWN = 0.3;
/** What the pointer did before says nothing about the throw, in milliseconds. */
const RECENT = 80;

/** Speed at which it slows down: 1 at the start, 0 at the end. */
const slowing = (part: number) => (1 - Math.min(Math.max(0, part), 1)) ** 3;

/** Where a throw goes. Null if it is not one: the nearest cover will do. */
export function glide(
  from: number,
  /** In pixels per millisecond, negative to the left. */
  speed: number,
  inertia: number,
  /** Distance between two covers, and position of the last one. */
  step: number,
  last: number,
): Glide | null {
  const lasting = (inertia / INERTIA.max) * LONGEST;
  if (!lasting || Math.abs(speed) < THROWN) return null;
  const forward = Math.sign(speed);
  let to = Math.round((from + (speed * lasting) / 4) / step) * step;
  // Never backwards, even after a short way.
  if ((to - from) * forward <= 0) to += forward * step;
  to = Math.min(Math.max(0, to), last);
  if ((to - from) * forward < 1) return null;
  // Lasts what it takes to start at this very speed and stop there.
  return { from, to, duration: (4 * (to - from)) / speed };
}

/** Where it is after some time, in milliseconds. */
export function position({ from, to, duration }: Glide, elapsed: number): number {
  if (elapsed >= duration) return to;
  const left = 1 - Math.max(0, elapsed) / duration;
  return to - (to - from) * left ** 4;
}

/** How fast it goes then, in pixels per millisecond. */
export function speedAt({ from, to, duration }: Glide, elapsed: number): number {
  return ((4 * (to - from)) / duration) * slowing(elapsed / duration);
}

/** Speed of a pointer, from its last places. */
export class Tracker {
  private places: { x: number; at: number }[] = [];

  add(x: number, at: number): void {
    this.places = [...this.places.filter((place) => at - place.at <= RECENT), { x, at }];
  }

  /** At the release: 0 if it stopped before. */
  speed(now: number): number {
    const recent = this.places.filter((place) => now - place.at <= RECENT);
    const [first, last] = [recent[0], recent[recent.length - 1]];
    return recent.length < 2 || last.at === first.at ? 0 : (last.x - first.x) / (now - first.at);
  }
}
