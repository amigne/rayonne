import { describe, expect, it } from 'vitest';
import { glide, INERTIA, position, speedAt, Tracker } from '../src/lib/glide';

const step = 97;
const last = step * 999;
const from = step * 500 + 31;

describe('a throw', () => {
  const speeds = [0.3, 0.5, 1, 3, 10, 40].flatMap((speed) => [speed, -speed]);

  it.each(speeds)('goes on at %d px/ms, slows down and stops on a cover', (speed) => {
    for (const inertia of [10, INERTIA.usual, INERTIA.max]) {
      const way = glide(from, speed, inertia, step, last)!;
      expect(way.to % step).toBe(0);
      expect(way.duration).toBeLessThan(5500);
      expect(position(way, 0)).toBeCloseTo(from);
      expect(speedAt(way, 0)).toBeCloseTo(speed);
      expect(position(way, way.duration)).toBe(way.to);
      // Never faster than before, nor backwards.
      let [before, distance] = [from, Infinity];
      for (let at = 16; at < way.duration + 16; at += 16) {
        const now = position(way, at);
        const moved = (now - before) * Math.sign(speed);
        expect(moved).toBeGreaterThanOrEqual(0);
        expect(moved).toBeLessThanOrEqual(distance + 1e-9);
        // The last part is not a whole one.
        [before, distance] = [now, at + 16 > way.duration ? Infinity : moved];
      }
    }
  });

  it('goes further when it is faster, or has more inertia', () => {
    const far = (speed: number, inertia: number) => glide(0, speed, inertia, step, last)!.to;
    expect(far(4, 50)).toBeGreaterThan(far(1, 50));
    expect(far(2, 100)).toBeGreaterThan(far(2, 20));
  });

  it('stops at the first and last books', () => {
    expect(glide(step * 2, -20, 100, step, last)).toMatchObject({ to: 0 });
    expect(glide(last - step, 20, 100, step, last)).toMatchObject({ to: last });
    expect(glide(0, -20, 100, step, last)).toBeNull();
    expect(glide(last, 20, 100, step, last)).toBeNull();
    expect(glide(0, 5, 100, step, 0)).toBeNull();
  });

  it('is not one when it is slow, or without inertia', () => {
    expect(glide(from, 0.1, 100, step, last)).toBeNull();
    expect(glide(from, 0, 100, step, last)).toBeNull();
    expect(glide(from, 10, 0, step, last)).toBeNull();
  });
});

describe('the speed of the pointer', () => {
  const moves = (...places: [number, number][]) => {
    const tracker = new Tracker();
    for (const [x, at] of places) tracker.add(x, at);
    return tracker;
  };

  it('is that of the last moments', () => {
    const tracker = moves([0, 0], [500, 100], [510, 960], [530, 980], [550, 1000]);
    expect(tracker.speed(1000)).toBeCloseTo(1);
    expect(moves([100, 0], [40, 30]).speed(30)).toBeCloseTo(-2);
  });

  it('is zero when it stopped, or never moved', () => {
    expect(moves([0, 0], [200, 50]).speed(400)).toBe(0);
    expect(moves([0, 0]).speed(1)).toBe(0);
    expect(new Tracker().speed(5)).toBe(0);
  });
});
