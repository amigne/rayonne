import { expect, it } from 'vitest';
import { isIn, touched, type Tiles } from '../src/lib/choosing';

// Four cards of 100 by 200 in a line, 10 apart; the third line has only two.
const grid: Tiles = { perLine: 4, width: 430, line: 200, gap: 10, total: 10 };
const places = (a: [number, number], b: [number, number], tiles = grid): number[] => {
  const area = touched({ x: a[0], y: a[1] }, { x: b[0], y: b[1] }, tiles);
  const all = Array.from({ length: tiles.total }, (_, i) => i);
  return area ? all.filter((i) => isIn(area, i, tiles.perLine)) : [];
};

it('chooses the books that a rectangle touches', () => {
  expect(places([105, 5], [115, 15])).toEqual([1]);
  expect(places([50, 100], [250, 300])).toEqual([0, 1, 2, 4, 5, 6]);
  // From any corner to the other.
  expect(places([250, 300], [50, 100])).toEqual([0, 1, 2, 4, 5, 6]);
  expect(places([-30, -30], [900, 900])).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
});

it('chooses nothing between or around the books', () => {
  expect(places([102, 5], [108, 150])).toEqual([]);
  expect(places([5, 202], [400, 208])).toEqual([]);
  expect(places([-30, 0], [-5, 600])).toEqual([]);
  expect(places([0, 700], [400, 800])).toEqual([]);
  // The last line is not full.
  expect(places([230, 450], [420, 500])).toEqual([]);
});

it('takes whole lines in the list', () => {
  const list: Tiles = { perLine: 1, width: 800, line: 52, gap: 0, total: 1000 };
  expect(places([700, 52], [710, 160], list)).toEqual([1, 2, 3]);
  expect(places([700, 51], [710, 51], list)).toEqual([0]);
});
