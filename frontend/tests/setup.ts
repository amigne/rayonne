// What jsdom lacks: it does not lay pages out, nor know the theme of the system.
import { afterAll, beforeEach } from 'vitest';

// Tests are in French, unless they choose a language.
Object.defineProperty(navigator, 'languages', { get: () => ['fr'], configurable: true });

Element.prototype.getClientRects = function (this: Element) {
  const shown = !this.closest('[hidden]');
  return (shown ? [new DOMRect(0, 0, 10, 10)] : []) as unknown as DOMRectList;
};

/** The dark theme of the system, that tests can change. */
export const system = {
  dark: false,
  listeners: new Set<() => void>(),
  setDark(dark: boolean): void {
    this.dark = dark;
    this.listeners.forEach((listener) => listener());
  },
};
window.matchMedia = ((media: string) => ({
  media,
  get matches() {
    return system.dark;
  },
  addEventListener: (_: string, listener: () => void) => system.listeners.add(listener),
  removeEventListener: (_: string, listener: () => void) => system.listeners.delete(listener),
})) as unknown as typeof window.matchMedia;

beforeEach(() => {
  localStorage.clear();
  document.body.innerHTML = '';
});

// What still waits when the tests of a file end would run without a page.
const timers = new Set<ReturnType<typeof setInterval>>();
const { setInterval: start } = globalThis;
globalThis.setInterval = ((work: () => void, ms?: number) => {
  const timer = start(work, ms);
  timers.add(timer);
  return timer;
}) as typeof setInterval;

afterAll(() => timers.forEach((timer) => clearInterval(timer)));
