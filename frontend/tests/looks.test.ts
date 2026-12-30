import { expect, it } from 'vitest';
import { titleFit } from '../src/lib/looks';

it('writes the title of a made cover as large as nothing is cut', () => {
  expect(titleFit('Emma').size).toBe(13);
  // One long word is enough.
  expect(titleFit('Extraordinaires').size).toBe(8);
  const long = 'Vingt mille lieues sous les mers et autres voyages extraordinaires';
  expect(titleFit(long).size).toBeLessThan(10);
  // Lines of Chinese end anywhere.
  expect(titleFit('红楼梦').size).toBe(13);
  expect(titleFit('紅樓夢'.repeat(12)).size).toBeLessThan(13);
  expect(titleFit('Voyage à 東京')).toEqual({ size: 13, lines: 5 });
  // Nothing can make this one fit: it is cut after the last line that does.
  expect(titleFit('word '.repeat(200))).toEqual({ size: 6, lines: 12 });
  expect(titleFit('')).toEqual({ size: 13, lines: 5 });
});
