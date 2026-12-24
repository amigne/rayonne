import { writable } from 'svelte/store';

/** Thème choisi par l'utilisateur. `system` suit `prefers-color-scheme`. */
export type Theme = 'light' | 'dark' | 'system';

const KEY = 'theme';

function stored(): Theme {
  try {
    const v = localStorage.getItem(KEY);
    if (v === 'light' || v === 'dark' || v === 'system') return v;
  } catch {
    /* stockage indisponible */
  }
  return 'system';
}

const prefersDark = (): MediaQueryList => window.matchMedia('(prefers-color-scheme: dark)');

/** Résout `system` vers le thème effectif en lisant la préférence OS. */
function resolve(t: Theme): 'light' | 'dark' {
  if (t === 'system') return prefersDark().matches ? 'dark' : 'light';
  return t;
}

/** Applique le thème effectif sur <html> via l'attribut data-theme. */
function apply(t: Theme): void {
  document.documentElement.dataset.theme = resolve(t);
}

let current: Theme = stored();

export const theme = writable<Theme>(current);

theme.subscribe((t) => {
  current = t;
  try {
    localStorage.setItem(KEY, t);
  } catch {
    /* stockage indisponible */
  }
  apply(t);
});

// Quand le thème est « system », suivre en direct les changements de l'OS.
prefersDark().addEventListener('change', () => {
  if (current === 'system') apply(current);
});

export function setTheme(t: Theme): void {
  theme.set(t);
}

const ORDER: Theme[] = ['light', 'dark', 'system'];

/** The theme that follows `t` when going through them one by one. */
export function nextTheme(t: Theme): Theme {
  return ORDER[(ORDER.indexOf(t) + 1) % ORDER.length];
}
