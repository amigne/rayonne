import { describe, expect, it } from 'vitest';
import { onlyChanges, repeatedType } from '../src/lib/identifiers';

const isbn = (val: string) => ({ type: 'isbn', val });
const doi = (val: string) => ({ type: 'doi', val });

describe('identifiers that are saved', () => {
  it('keep those that came since the record was read', () => {
    expect(onlyChanges([isbn('1')], [isbn('2')], [isbn('1'), doi('a')])).toEqual([
      doi('a'),
      isbn('2'),
    ]);
  });

  it('go when they were removed, whatever their new value', () => {
    expect(onlyChanges([isbn('1'), doi('a')], [doi('a')], [isbn('3'), doi('b')])).toEqual([
      doi('b'),
    ]);
  });

  it('can be added while others are there', () => {
    expect(onlyChanges([], [isbn('1')], [doi('a')])).toEqual([doi('a'), isbn('1')]);
  });
});

it('two identifiers of the same type are noticed', () => {
  expect(repeatedType([isbn('1'), doi('a')])).toBeUndefined();
  expect(repeatedType([isbn('1'), { type: ' ISBN ', val: '2' }])).toBe('isbn');
  // An empty one is not saved.
  expect(repeatedType([isbn('1'), isbn(' ')])).toBeUndefined();
});
