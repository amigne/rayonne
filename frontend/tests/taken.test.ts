import { describe, expect, it } from 'vitest';
import { coverBox } from '../src/lib/taken';

const room = { left: 250, top: 60, width: 900, height: 600 };
const spine = (left: number, top: number) => ({ left, top, width: 30, height: 212 });

describe('the cover of a book taken off its shelf', () => {
  it('is in front of its place', () => {
    const cover = coverBox(spine(600, 300), room);
    expect(cover.left + cover.width / 2).toBe(615);
    expect(cover.top + cover.height / 2).toBe(406);
    expect(cover.width / cover.height).toBeCloseTo(2 / 3);
  });

  it.each([
    ['the first of the first shelf', 250, 40],
    ['the last of the last shelf', 1120, 600],
    ['one that is only partly on screen', 600, -100],
  ])('is entirely visible: %s', (_, left, top) => {
    const cover = coverBox(spine(left, top), room);
    expect(cover.left).toBeGreaterThan(room.left);
    expect(cover.top).toBeGreaterThan(room.top);
    expect(cover.left + cover.width).toBeLessThan(room.left + room.width);
    expect(cover.top + cover.height).toBeLessThan(room.top + room.height);
  });

  it('is smaller when there is little room', () => {
    const small = { left: 0, top: 50, width: 130, height: 200 };
    const cover = coverBox(spine(20, 20), small);
    expect(cover.width).toBeLessThan(130);
    expect(cover.height).toBeLessThan(200);
  });
});
