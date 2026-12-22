import { writable, derived } from 'svelte/store';

export type Locale = 'fr' | 'en';

type Dict = Record<string, string>;

const messages: Record<Locale, Dict> = {
  fr: {
    tagline: 'Votre bibliothèque d’ebooks, multi-utilisateur et chiffrée.',
    email: 'Adresse e-mail',
    password: 'Mot de passe',
    totp_code: 'Code à usage unique',
    sign_in: 'Se connecter',
    signing_in: 'Connexion…',
    totp_prompt: 'Saisissez le code de votre application d’authentification.',
    sign_out: 'Se déconnecter',
    libraries: 'Bibliothèques',
    no_libraries: 'Aucune bibliothèque accessible.',
    search: 'Rechercher un titre…',
    sort: 'Tri',
    sort_title: 'Titre',
    sort_recent: 'Récents',
    sort_series: 'Série',
    view_list: 'Liste',
    view_grid: 'Grille',
    view_shelves: 'Rayons',
    view_carousel: 'Carrousel',
    download: 'Télécharger',
    read: 'Lire',
    back: 'Retour',
    no_books: 'Aucun livre.',
    loading: 'Chargement…',
    no_cover: 'Sans couverture',
    series: 'Série',
    tags: 'Étiquettes',
    languages: 'Langues',
    publisher: 'Éditeur',
    comments: 'Description',
    identifiers: 'Identifiants',
    formats: 'Formats',
    prev: 'Précédent',
    next: 'Suivant',
    saving: 'Position enregistrée',
    cannot_read: 'Ce format n’est pas lisible en ligne ; téléchargez-le.',
    page: 'Page',
    your_rating: 'Votre note',
    review_ph: 'Votre critique (facultatif)',
    save: 'Enregistrer',
    saved: 'Enregistré',
    community: 'Avis des lecteurs',
    no_reviews: 'Aucun avis pour l’instant.',
    average: 'Moyenne',
  },
  en: {
    tagline: 'Your multi-user, encrypted ebook library.',
    email: 'Email address',
    password: 'Password',
    totp_code: 'One-time code',
    sign_in: 'Sign in',
    signing_in: 'Signing in…',
    totp_prompt: 'Enter the code from your authenticator app.',
    sign_out: 'Sign out',
    libraries: 'Libraries',
    no_libraries: 'No accessible library.',
    search: 'Search a title…',
    sort: 'Sort',
    sort_title: 'Title',
    sort_recent: 'Recent',
    sort_series: 'Series',
    view_list: 'List',
    view_grid: 'Grid',
    view_shelves: 'Shelves',
    view_carousel: 'Carousel',
    download: 'Download',
    read: 'Read',
    back: 'Back',
    no_books: 'No books.',
    loading: 'Loading…',
    no_cover: 'No cover',
    series: 'Series',
    tags: 'Tags',
    languages: 'Languages',
    publisher: 'Publisher',
    comments: 'Description',
    identifiers: 'Identifiers',
    formats: 'Formats',
    prev: 'Previous',
    next: 'Next',
    saving: 'Position saved',
    cannot_read: 'This format cannot be read online; download it.',
    page: 'Page',
    your_rating: 'Your rating',
    review_ph: 'Your review (optional)',
    save: 'Save',
    saved: 'Saved',
    community: 'Readers’ reviews',
    no_reviews: 'No reviews yet.',
    average: 'Average',
  },
};

export const locale = writable<Locale>('fr');

export function setLocale(l: Locale): void {
  locale.set(l);
}

/** Traduction réactive : `$t('clé')`. */
export const t = derived(
  locale,
  ($locale) =>
    (key: string): string =>
      messages[$locale][key] ?? key,
);
