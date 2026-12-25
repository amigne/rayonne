import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { get } from 'svelte/store';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ApiError } from '../src/lib/api';
import {
  countBooks,
  explain,
  firstLocale,
  languageName,
  locale,
  messages,
  setLocale,
  t,
} from '../src/lib/i18n';

afterEach(() => setLocale('fr'));

describe('translations', () => {
  it('have the same keys in French and in English', () => {
    expect(Object.keys(messages.en).sort()).toEqual(Object.keys(messages.fr).sort());
  });

  it('are never empty', () => {
    for (const texts of Object.values(messages)) {
      expect(Object.entries(texts).filter(([, text]) => !text.trim())).toEqual([]);
    }
  });

  it('have the same variable parts in both languages', () => {
    const parts = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort();
    for (const key of Object.keys(messages.fr)) {
      expect(parts(messages.en[key]), key).toEqual(parts(messages.fr[key]));
    }
  });

  it('follow the language', () => {
    expect(get(t)('sign_in')).toBe('Se connecter');
    setLocale('en');
    expect(get(locale)).toBe('en');
    expect(get(t)('sign_in')).toBe('Sign in');
  });

  it('show the key when there is none', () => {
    expect(get(t)('no_such_key')).toBe('no_such_key');
  });
});

describe('the first language', () => {
  const browser = (...languages: string[]) =>
    vi.spyOn(navigator, 'languages', 'get').mockReturnValue(languages);
  afterEach(() => vi.restoreAllMocks());

  it('is that of the browser, or English', () => {
    browser('de', 'fr-CH', 'en');
    expect(firstLocale()).toBe('fr');
    browser('EN-gb', 'fr');
    expect(firstLocale()).toBe('en');
    browser('de');
    expect(firstLocale()).toBe('en');
    browser();
    expect(firstLocale()).toBe('en');
  });

  it('is the one that was chosen, if there is one', () => {
    browser('fr');
    setLocale('en');
    expect(firstLocale()).toBe('en');
    localStorage.setItem('language', 'constructor');
    expect(firstLocale()).toBe('fr');
  });
});

describe('explain', () => {
  it('translates the codes of the server', () => {
    setLocale('en');
    const error = new ApiError(422, 'illisible', 'damaged');
    expect(get(explain)(error)).toBe(messages.en.rejected_damaged);
  });

  it('puts the values of the server in the text', () => {
    const params = { max: 1200 };
    const error = new ApiError(413, 'the file is larger', 'file_too_large', params);
    expect(get(explain)(error)).toContain('1\u202f200 Mo');
    setLocale('en');
    expect(get(explain)(error)).toContain('1,200 MB');
  });

  it('never shows what the server writes', () => {
    const generic = messages.fr.error_generic;
    expect(get(explain)(new ApiError(502, 'Bad Gateway'))).toBe(generic);
    expect(get(explain)(new ApiError(400, 'new', 'a_code_from_the_future'))).toBe(generic);
    expect(get(explain)(new Error('internal details'))).toBe(generic);
    expect(get(explain)(new TypeError('Failed to fetch'))).toBe(messages.fr.error_network);
  });

  it('has a text for every code of the server, in both languages', () => {
    const errors = readFileSync(join(import.meta.dirname, '../../backend/src/error.rs'), 'utf-8');
    const list = /const CODES: &\[&str\] = &\[([^\]]+)\]/;
    const codes = [...list.exec(errors)![1].matchAll(/"(\w+)"/g)].map((match) => match[1]);
    expect(codes.length).toBeGreaterThan(50);
    for (const language of ['fr', 'en'] as const) {
      const texts = messages[language];
      expect(codes.filter((code) => !texts[`rejected_${code}`])).toEqual([]);
    }
  });

  it('has a text for what is not an error', () => {
    expect(get(explain)('?')).toBe(messages.fr.error_generic);
  });
});

it('counts books in both languages', () => {
  expect(get(countBooks)(0)).toBe('0 livre');
  expect(get(countBooks)(2)).toBe('2 livres');
  setLocale('en');
  expect(get(countBooks)(0)).toBe('0 books');
  expect(get(countBooks)(1)).toBe('1 book');
  expect(get(countBooks)(50000)).toBe('50,000 books');
});

it('names languages, and leaves unknown codes alone', () => {
  expect(languageName('fra', 'fr')).toBe('français');
  expect(languageName('fra', 'en')).toBe('French');
  expect(languageName('not a code', 'en')).toBe('not a code');
});
