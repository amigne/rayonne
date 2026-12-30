/** Calls `resized` when something on the page of this element changes size, before it is drawn. */
export function onResize(element: HTMLElement, resized: () => void): (() => void) | undefined {
  const around = element.closest('main');
  if (!around || typeof ResizeObserver === 'undefined') return;
  const observer = new ResizeObserver(resized);
  observer.observe(around);
  return () => observer.disconnect();
}
