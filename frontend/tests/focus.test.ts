import { expect, it } from 'vitest';
import { focusables, holdPage, keepFocus } from '../src/lib/focus';

function panel(): HTMLElement {
  document.body.innerHTML = `
    <button id="outside"></button>
    <div id="panel" tabindex="-1">
      <button id="first"></button>
      <button disabled></button>
      <button hidden></button>
      <span tabindex="-1"></span>
      <a id="link" href="/"></a>
      <input id="last" />
    </div>`;
  return document.getElementById('panel')!;
}

/** Presses Tab, and tells whether the browser was left to move the focus. */
function tab(from: string, element: HTMLElement, shiftKey = false): boolean {
  document.getElementById(from)!.focus();
  const event = new KeyboardEvent('keydown', { key: 'Tab', shiftKey, cancelable: true });
  keepFocus(event, element);
  return !event.defaultPrevented;
}

it('finds what can take the focus, in order', () => {
  expect(focusables(panel()).map((el) => el.id)).toEqual(['first', 'link', 'last']);
  expect(focusables(undefined)).toEqual([]);
});

it('goes round the panel with Tab', () => {
  const element = panel();
  expect(tab('last', element)).toBe(false);
  expect(document.activeElement?.id).toBe('first');
  expect(tab('first', element, true)).toBe(false);
  expect(document.activeElement?.id).toBe('last');
  expect(tab('link', element)).toBe(true);
});

it('goes round a panel that has two elements', () => {
  const element = panel();
  document.getElementById('link')!.remove();
  expect(tab('first', element)).toBe(true);
  expect(tab('last', element, true)).toBe(true);
  expect(tab('last', element)).toBe(false);
  expect(document.activeElement?.id).toBe('first');
  expect(tab('first', element, true)).toBe(false);
  expect(document.activeElement?.id).toBe('last');
});

it('brings the focus back when it is outside', () => {
  const element = panel();
  tab('outside', element);
  expect(document.activeElement?.id).toBe('first');
  tab('panel', element, true);
  expect(document.activeElement?.id).toBe('last');
});

it('lets the page scroll again as before', () => {
  document.documentElement.style.overflow = 'clip';
  const release = holdPage();
  expect(document.documentElement.style.overflow).toBe('hidden');
  release();
  expect(document.documentElement.style.overflow).toBe('clip');
});
