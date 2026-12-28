// Keyboard focus in the panels that cover the page.

const FOCUSABLE = 'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

/** What can take the focus in a panel, in order. */
export function focusables(panel: HTMLElement | undefined): HTMLElement[] {
  return Array.from(panel?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []).filter(
    (el) => !el.hasAttribute('disabled') && el.tabIndex >= 0 && el.getClientRects().length > 0,
  );
}

/** On Tab, goes round the panel instead of leaving it. */
export function keepFocus(e: KeyboardEvent, panel: HTMLElement | undefined): void {
  if (e.key !== 'Tab' || !panel) return;
  const items = focusables(panel);
  if (!items.length) return;
  const now = document.activeElement;
  // The panel itself has the focus when it opens.
  const outside = now === panel || !panel.contains(now);
  if (e.shiftKey && (outside || now === items[0])) {
    e.preventDefault();
    items[items.length - 1].focus();
  } else if (!e.shiftKey && (!panel.contains(now) || now === items[items.length - 1])) {
    e.preventDefault();
    items[0].focus();
  }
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
