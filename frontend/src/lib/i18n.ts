import { writable, derived } from 'svelte/store';

export type Locale = 'fr' | 'en';

type Dict = Record<string, string>;

const messages: Record<Locale, Dict> = {
  fr: {
    tagline: 'Votre bibliothèque d’ebooks, multi-utilisateur et chiffrée.',
    backend: 'État du serveur',
  },
  en: {
    tagline: 'Your multi-user, encrypted ebook library.',
    backend: 'Backend status',
  },
};

export const locale = writable<Locale>('fr');

export function setLocale(l: Locale): void {
  locale.set(l);
}

/** Fonction de traduction réactive : `$t('clé')`. */
export const t = derived(
  locale,
  ($locale) => (key: string): string => messages[$locale][key] ?? key,
);
