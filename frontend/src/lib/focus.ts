// Keyboard focus in the panels that cover the page.

import { tick } from 'svelte';

const FOCUSABLE = 'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

/** What can take the focus in a panel, in order. */
export function focusables(panel: HTMLElement | undefined): HTMLElement[] {
  return Array.from(panel?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []).filter(
    (el) => !el.hasAttribute('disabled') && el.tabIndex >= 0 && el.getClientRects().length > 0,
  );
}

/**
 * On Tab, goes round the panel instead of leaving it. The messages over it, which can have a
 * button to undo, come after its last element.
 */
export function keepFocus(e: KeyboardEvent, panel: HTMLElement | undefined): void {
  if (e.key !== 'Tab' || !panel) return;
  const inside = focusables(panel);
  const over = document.querySelector<HTMLElement>('.notices');
  const items = [...inside, ...(panel.contains(over) ? [] : focusables(over ?? undefined))];
  if (!items.length) return;
  const now = document.activeElement as HTMLElement;
  const at = items.indexOf(now);
  // The panel itself has the focus when it opens.
  if (at < 0 && panel.contains(now) && !(e.shiftKey && now === panel)) return;
  const last = items.length - 1;
  const to = at < 0 ? (e.shiftKey ? last : 0) : (at + (e.shiftKey ? last : 1)) % items.length;
  // Between two elements of the same place, the browser does it.
  const near = to - at === (e.shiftKey ? -1 : 1) && to < inside.length === at < inside.length;
  if (at >= 0 && near) return;
  e.preventDefault();
  items[to].focus();
}

/** Keeps the page from scrolling behind a panel; the result lets it scroll again. */
export function holdPage(): () => void {
  const page = document.documentElement;
  // Without its scroll bar the page would get wider, and the list laid out anew.
  const bar = window.innerWidth - page.clientWidth;
  const { overflow } = page.style;
  const { paddingRight } = document.body.style;
  page.style.overflow = 'hidden';
  document.body.style.paddingRight = `${bar}px`;
  return () => {
    page.style.overflow = overflow;
    document.body.style.paddingRight = paddingRight;
  };
}

/**
 * Gives the focus to the first of these selectors that is there once the page has changed, when what
 * had it goes away. The panel itself is the last resort.
 */
export async function refocus(
  panel: HTMLElement | undefined,
  ...selectors: string[]
): Promise<void> {
  await tick();
  if (!panel?.isConnected) return;
  for (const selector of selectors) {
    const found = panel.querySelector<HTMLElement>(selector);
    if (!found) continue;
    found.focus();
    return;
  }
  panel.focus();
}
