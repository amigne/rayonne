import { writable } from 'svelte/store';

/** The theme that the user chose. `system` follows `prefers-color-scheme`. */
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

/** The theme to show: for `system`, the one of the system. */
function resolve(t: Theme): 'light' | 'dark' {
  if (t === 'system') return prefersDark().matches ? 'dark' : 'light';
  return t;
}

let current: Theme = stored();

/** The theme on screen, which can change with the system. */
export const shownTheme = writable(resolve(current));

/** Applies it, with the data-theme attribute of <html>. */
function apply(t: Theme): void {
  const shown = resolve(t);
  document.documentElement.dataset.theme = shown;
  shownTheme.set(shown);
}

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

// Follows the system when it changes.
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
