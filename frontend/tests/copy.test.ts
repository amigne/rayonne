// Browsers only give the clipboard to pages over HTTPS: there is another way to copy.
import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import CopyButton from '../src/components/CopyButton.svelte';
import { messages } from '../src/lib/i18n';

const fr = messages.fr;
let selected = '';
function former(works: boolean) {
  document.execCommand = vi.fn(() => {
    const area = document.activeElement as HTMLTextAreaElement;
    selected = area.value.slice(area.selectionStart, area.selectionEnd);
    return works;
  });
}

afterEach(() => {
  selected = '';
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, 'execCommand');
});

it.each([true, false])('copies without HTTPS, and knows whether it did: %s', async (works) => {
  const user = userEvent.setup();
  vi.stubGlobal('navigator', { userAgent: '', clipboard: undefined });
  former(works);
  const onCopied = vi.fn();
  render(CopyButton, { text: 'one\ntwo', onCopied });
  const button = screen.getByRole('button', { name: fr.copy });
  await user.click(button);
  expect(selected).toBe('one\ntwo');
  expect(onCopied).toHaveBeenCalledTimes(works ? 1 : 0);
  expect(button.textContent).toBe(works ? fr.copied : fr.copy);
  expect(screen.queryAllByText(fr.copy_refused)).toHaveLength(works ? 0 : 1);
  expect(document.querySelector('textarea')).toBeNull();
  expect(document.activeElement).toBe(button);
});
