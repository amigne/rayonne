import { get } from 'svelte/store';
import { afterEach, describe, expect, it } from 'vitest';
import { ApiError } from '../src/lib/api';
import { countBooks, explain, languageName, locale, messages, setLocale, t } from '../src/lib/i18n';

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

describe('explain', () => {
  it('translates the codes of the server', () => {
    setLocale('en');
    const error = new ApiError(422, 'illisible', 'damaged');
    expect(get(explain)(error)).toBe(messages.en.rejected_damaged);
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
