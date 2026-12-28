import { derived, writable } from 'svelte/store';
import { api, type Language } from './api';
import { languageName as usualName, locale, type Locale } from './i18n';

/** The languages that documents can have, once something needed them. */
const list = writable<Language[]>([]);
let loading: Promise<void> | undefined;

/** Asks for them once. Fails if they cannot be had, and can then be tried again. */
export function loadLanguages(): Promise<void> {
  loading ??= api.languages().then(
    ({ languages }) => list.set(languages),
    (error: unknown) => {
      loading = undefined;
      throw error;
    },
  );
  return loading;
}

/** A text for comparisons: without capitals, accents, spaces or punctuation. */
export function plain(text: string): string {
  const letters = text.normalize('NFD').replace(/[\u0300-\u036f]/g, '');
  return letters.replace(/[^\p{L}\p{N}\p{M}+#]/gu, '').toLowerCase();
}

const byCode = derived(
  list,
  ($list) => new Map($list.map((language) => [language.code, language])),
);

/** Whether the list is there. */
export const languagesReady = derived(list, ($list) => $list.length > 0);

/** Whether a code is that of a language. All of them are until the list is there. */
export const isLanguage = derived(
  byCode,
  ($byCode) =>
    (code: string): boolean =>
      !$byCode.size || $byCode.has(code),
);

/** "fra" → "français". What is not a language stays as it is. */
export const languageName = derived(
  [byCode, locale],
  ([$byCode, $locale]) =>
    (code: string): string => {
      const known = $byCode.get(code);
      if (known) return known[$locale];
      const name = usualName(code, $locale);
      // The browser only knows the most common ones.
      if (name === code && /^[a-z]{3}$/.test(code)) loadLanguages().catch(() => {});
      return name;
    },
);

function prepare(languages: Language[], $locale: Locale) {
  return languages.map((language) => {
    const { code, en, fr, also = [] } = language;
    return { language, name: plain(language[$locale]), others: [code, en, fr, ...also].map(plain) };
  });
}
const prepared = derived([list, locale], ([$list, $locale]) => prepare($list, $locale));

/** The language that has this name, in any way of writing it, or this code. */
export const findLanguage = derived(prepared, ($prepared) => {
  const found = new Map<string, Language>();
  const add = (key: string, language: Language) => {
    if (!found.has(key)) found.set(key, language);
  };
  // What is on screen comes first, then codes: a few names are the code of another one.
  for (const { language, name } of $prepared) add(name, language);
  for (const { language, others } of $prepared) add(others[0], language);
  for (const { language, others } of $prepared) for (const other of others) add(other, language);
  return (text: string): Language | undefined => found.get(plain(text));
});

/** Languages whose name has this text: those in use first, then those that start with it. */
export const suggestLanguages = derived(
  [prepared, byCode],
  ([$prepared, $byCode]) =>
    (text: string, used: string[]): Language[] => {
      const asked = plain(text);
      if (!asked) return used.flatMap((code) => $byCode.get(code) ?? []);
      const rank = ({ language, name, others }: (typeof $prepared)[number]): number => {
        const starts = name.startsWith(asked);
        if (!starts && !name.includes(asked) && !others.some((o) => o.startsWith(asked))) return -1;
        const place = used.indexOf(language.code);
        if (place >= 0) return place;
        return used.length + (name === asked ? 0 : starts ? 1 : 2);
      };
      return $prepared
        .map((entry) => ({ language: entry.language, rank: rank(entry), name: entry.name }))
        .filter((entry) => entry.rank >= 0)
        .sort((a, b) => a.rank - b.rank || a.name.length - b.name.length)
        .slice(0, 20)
        .map((entry) => entry.language);
    },
);
