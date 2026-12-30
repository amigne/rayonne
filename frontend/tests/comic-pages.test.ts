import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import ComicPages from '../src/components/ComicPages.svelte';
import * as downloads from '../src/lib/download';
import { messages } from '../src/lib/i18n';

const fr = messages.fr;
const MIB = 1024 * 1024;
let asked: number[];
let freed: string[];
/** Pages that the browser cannot show. */
let refused: number[];

/** A page with this size, without its content. */
function open(size: number, count = 12, start = 4) {
  vi.spyOn(downloads, 'download').mockImplementation((path) => {
    const n = Number(path.split('/').pop());
    asked.push(n);
    return Promise.resolve({ size, n } as unknown as Blob);
  });
  const onTurn = vi.fn();
  render(ComicPages, {
    bookId: 'b',
    format: 'CBZ',
    count,
    start,
    double: false,
    rtl: false,
    onTurn,
    onShown: vi.fn(),
  });
  return onTurn;
}

beforeEach(() => {
  [asked, freed, refused] = [[], [], []];
  URL.createObjectURL = (file) => `blob:${(file as unknown as { n: number }).n}`;
  URL.revokeObjectURL = (url) => freed.push(url);
  HTMLImageElement.prototype.decode = function (this: HTMLImageElement) {
    const n = Number(this.src.split(':').pop());
    return refused.includes(n) ? Promise.reject(new Error('no')) : Promise.resolve();
  };
});
afterEach(() => vi.restoreAllMocks());

it('prepares the pages around the one on screen', async () => {
  open(MIB);
  await waitFor(() => expect(asked.sort((a, b) => a - b)).toEqual([2, 3, 4, 5, 6, 7]));
});

it('prepares only the next one of large pages, and frees those before', async () => {
  open(40 * MIB, 12, 4);
  await waitFor(() => expect(asked).toEqual([4, 5]));
  await screen.findByAltText(`${fr.page} 5`);
});

it('goes on after a page that the browser cannot show', async () => {
  refused = [4];
  const onTurn = open(40 * MIB);
  expect((await screen.findByRole('alert')).textContent).toContain(fr.page_too_large);
  await userEvent.click(screen.getByRole('button', { name: fr.page_next }));
  await screen.findByAltText(`${fr.page} 6`);
  expect(screen.queryByRole('alert')).toBeNull();
  expect(onTurn).toHaveBeenLastCalledWith(5, 5);
  expect(freed).toContain('blob:4');
});

it('has no next page after the last one', async () => {
  refused = [2];
  open(MIB, 3, 2);
  expect((await screen.findByRole('alert')).textContent).toContain(fr.page_unreadable);
  expect(screen.queryByRole('button', { name: fr.page_next })).toBeNull();
});
