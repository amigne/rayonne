import { readFileSync } from 'node:fs';
import { get } from 'svelte/store';
import { beforeEach, describe, expect, it } from 'vitest';
import type { CleanedFile } from '../src/lib/api';
import { decisionText, logText, merged, resultText } from '../src/lib/cleaning';
import { locale, messages } from '../src/lib/i18n';

const file = (more: Partial<CleanedFile> = {}): CleanedFile => ({
  number: 1,
  book_id: 'a',
  type: 'book',
  title: 'Emma',
  issue: null,
  format: 'EPUB',
  at: '2026-12-26T10:00:00Z',
  result: 'cleaned',
  detail: null,
  decisions: [],
  hidden: 0,
  left_out: 0,
  ...more,
});

/** Names of the variants of an enum of the server, as it sends them. */
function variants(path: string, name: string): string[] {
  const source = readFileSync(`../backend/src/clean/${path}`, 'utf8');
  const body = source.split(`pub enum ${name} {`)[1].split('\n}')[0];
  const found = [...body.matchAll(/^ {4}([A-Z]\w+)/gm)].map((m) => m[1]);
  return found.map((v) => v.replace(/(?!^)[A-Z]/g, (c) => `_${c}`).toLowerCase());
}

beforeEach(() => locale.set('en'));

describe('the log of the cleaning', () => {
  it('has a text for each code of the server', () => {
    const wanted = [
      ...variants('log.rs', 'Code').map((code) => `clean_${code}`),
      ...variants('verify.rs', 'Difference').map((code) => `clean_difference_${code}`),
      ...variants('mod.rs', 'Reason').map((code) => `clean_result_${code}`),
      ...['cleaned', 'unchanged', 'unavailable', 'interrupted'].map((r) => `clean_result_${r}`),
    ];
    expect(wanted.length).toBeGreaterThan(35);
    for (const language of ['fr', 'en'] as const) {
      const texts: Record<string, string> = messages[language];
      expect(wanted.filter((key) => !texts[key])).toEqual([]);
    }
  });

  it('tells what was decided, with the sizes', () => {
    const say = get(decisionText);
    expect(say({ code: 'removed_junk', file: 'Thumbs.db', before: 5000, after: 0 })).toBe(
      'removed: left behind by a program or a system (5\u00a0kB)',
    );
    expect(say({ code: 'converted', file: 'a.bmp', to: 'a.png', before: 2e6, after: 3e5 })).toBe(
      'image converted to PNG: a.png (2\u00a0MB → 0.3\u00a0MB)',
    );
    expect(get(resultText)(file(), true)).toBe('This file would be made smaller.');
    expect(get(resultText)(file({ result: 'unchanged' }), true)).toBe(
      get(resultText)(file({ result: 'unchanged' })),
    );
    const detail = { difference: 'image', file: 'a.png' };
    expect(get(resultText)(file({ result: 'refused', detail }))).toBe(
      'File left as it was: the final check refused the new one. The pixels of an image differ. (a.png)',
    );
  });

  it('can be saved as text', () => {
    const decisions = [{ code: 'merged', file: 'b.jpg', to: 'a.jpg', before: 1000, after: 0 }];
    expect(get(logText)(file({ decisions, left_out: 3 })).split('\n')).toEqual([
      'Emma - EPUB - 2026-12-26T10:00:00Z',
      '  File made smaller.',
      '  - b.jpg: removed: a copy of a.jpg (1\u00a0kB)',
      '  The log of this file is too long: 3 decisions were not kept.',
    ]);
  });

  it('gives each file one place, the last one', () => {
    const [one, two] = [file(), file({ number: 2, book_id: 'b' })];
    const again = file({ number: 3, result: 'unchanged' });
    expect(merged([two, one], [again])).toEqual([again, two]);
    expect(merged([two], [one])).toEqual([two, one]);
  });
});
