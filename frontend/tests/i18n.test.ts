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
  tFor,
} from '../src/lib/i18n';
import { types } from '../src/lib/browse.svelte';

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

  it('are written as French is', () => {
    // A space before these signs would let them start a line.
    const wrong = /(^|\S) [:;?!%»]|« |\p{L}'\p{L}/u;
    expect(Object.entries(messages.fr).filter(([, text]) => wrong.test(text))).toEqual([]);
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
    const logged = vi.spyOn(console, 'error').mockImplementation(() => {});
    const byProxy = get(explain)(new ApiError(502, 'Bad Gateway'));
    expect(byProxy).toContain('502');
    expect(byProxy).not.toContain('Bad Gateway');
    expect(get(explain)(new ApiError(400, 'new', 'a_code_from_the_future'))).toBe(generic);
    expect(get(explain)(new Error('internal details'))).toBe(generic);
    // Developers find each of them in the console.
    expect(logged).toHaveBeenCalledTimes(3);
    logged.mockRestore();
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

  it('has a text for all that stops an import, in both languages', () => {
    const source = (path: string) =>
      readFileSync(join(import.meta.dirname, '../../backend/src', path), 'utf-8');
    const job = source('imports/job.rs');
    const all = (text: string, pattern: RegExp) =>
      [...text.matchAll(pattern)].map((match) => match[1]);
    // An address is checked again each time that the import goes on.
    const address = /pub fn https_url[^]*?\n}\n/.exec(source('webdav.rs'))![0];
    const waits = [
      ...all(job, /Wait\(\s*"(\w+)"/g),
      ...all(job, /SET problem = '(\w+)'/g),
      ...all(address, /Rejected\("(\w+)"/g),
    ];
    const ends = [
      ...all(job, /Halt::End\("\w+", Some\("(\w+)"\)\)/g),
      ...all(job, /code @ "(\w+)"/g),
    ];
    const files = [
      ...all(job, /Ok\(Err\("(\w+)"\)\)/g),
      ...all(job, /=> "(\w+)",\n/g),
      ...all(job, /reason: "(\w+)"/g),
    ];
    const keys = [
      ...waits.map((code) => `import_wait_${code}`),
      ...ends.map((code) => `import_end_${code}`),
      ...files.map((code) => `import_file_${code}`),
    ];
    for (const language of ['fr', 'en'] as const) {
      const texts = messages[language];
      expect(keys.filter((key) => !texts[key])).toEqual([]);
      // Nor texts for what the server no longer says.
      const known = Object.keys(texts).filter((key) => /^import_(wait|end|file)_/.test(key));
      expect(known.filter((key) => !keys.includes(key))).toEqual([]);
    }
  });

  it('has a text for what is not an error', () => {
    const logged = vi.spyOn(console, 'error').mockImplementation(() => {});
    expect(get(explain)('?')).toBe(messages.fr.error_generic);
    logged.mockRestore();
  });
});

it('counts documents in both languages, by their type if they have the same', () => {
  expect(get(countBooks)(0)).toBe('0 document');
  expect(get(countBooks)(2)).toBe('2 documents');
  expect(get(countBooks)(2, 'comic')).toBe('2 bandes dessinées');
  setLocale('en');
  expect(get(countBooks)(0)).toBe('0 documents');
  expect(get(countBooks)(1, 'newspaper')).toBe('1 newspaper');
  expect(get(countBooks)(50000, 'book')).toBe('50,000 books');
});

it('uses the words of a type where it has some', () => {
  expect(get(tFor)('series_index', 'comic')).toBe('Tome');
  expect(get(tFor)('series_index', 'book')).toBe('Numéro dans la série');
  // Each word of a type also has one for the others.
  for (const texts of Object.values(messages)) {
    const own = Object.keys(texts).filter((key) => key.includes('__'));
    expect(own.filter((key) => !(key.split('__')[0] in texts))).toEqual([]);
    for (const type of types) {
      for (const key of [`type_${type}`, `types_${type}`, `audit_value_${type}`]) {
        expect(texts[key], key).toBeTruthy();
      }
    }
  }
});

it('names languages, and leaves unknown codes alone', () => {
  expect(languageName('fra', 'fr')).toBe('français');
  expect(languageName('fra', 'en')).toBe('French');
  expect(languageName('not a code', 'en')).toBe('not a code');
});
