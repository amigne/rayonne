import { beforeEach, describe, expect, it, vi } from 'vitest';
import { system } from './setup';

const shown = () => document.documentElement.dataset.theme;

/** Loads the module anew, as when the page opens. */
async function open(stored?: string) {
  if (stored) localStorage.setItem('theme', stored);
  return import('../src/lib/theme');
}

beforeEach(() => {
  vi.resetModules();
  system.listeners.clear();
  system.dark = false;
});

describe('theme', () => {
  it('follows the system at first, and when it changes', async () => {
    const { shownTheme } = await open();
    const told: string[] = [];
    shownTheme.subscribe((theme) => told.push(theme));
    expect(shown()).toBe('light');
    system.setDark(true);
    expect(shown()).toBe('dark');
    // An EPUB that is open follows it too.
    expect(told).toEqual(['light', 'dark']);
  });

  it('is kept for the next visit, whatever the system says', async () => {
    const { setTheme } = await open();
    setTheme('light');
    system.setDark(true);
    expect(shown()).toBe('light');
    expect(localStorage.getItem('theme')).toBe('light');
  });

  it('uses the one that was kept, unless it means nothing', async () => {
    await open('dark');
    expect(shown()).toBe('dark');
    vi.resetModules();
    await open('purple');
    expect(shown()).toBe('light');
  });

  it('goes through the three choices', async () => {
    const { nextTheme } = await open();
    expect(nextTheme('light')).toBe('dark');
    expect(nextTheme('dark')).toBe('system');
    expect(nextTheme('system')).toBe('light');
  });
});
