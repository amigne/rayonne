import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Detail from '../src/components/Detail.svelte';
import { api, type BookRecord } from '../src/lib/api';

const record = (formats: string[], last_format: string | null = null, id = 'a'): BookRecord =>
  ({
    id,
    title: 'Emma',
    library: 'Novels',
    library_id: 'l',
    type: 'book',
    authors: [],
    roles: {},
    issue: {},
    tags: [],
    languages: [],
    identifiers: [],
    formats: formats.map((format) => ({ format, size: 1, name: 'Emma', original_size: null })),
    sources: [],
    custom: [],
    custom_columns: [],
    completion: { state: 'done', doubts: [], origins: {} },
    status: 'unread',
    last_format,
  }) as unknown as BookRecord;

const onRead = vi.fn();
const props = {
  bookId: 'a',
  onRead,
  onClose: vi.fn(),
  onChanged: vi.fn(),
  onOpen: vi.fn(),
  onPublication: vi.fn(),
};
const main = () => screen.findByRole('button', { name: /^Lire(, |$)/ });
const triangle = () => screen.queryByRole('button', { name: 'Choisir le format' });

beforeEach(() => {
  // jsdom has no animations.
  Element.prototype.animate = (() => ({ cancel() {}, finished: Promise.resolve() })) as never;
  vi.stubGlobal('fetch', () => Promise.reject(new TypeError('offline')));
  vi.spyOn(api, 'contents').mockResolvedValue({ chapters: [], articles: [] });
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  onRead.mockClear();
});

it('chooses the format to read with the keyboard only', async () => {
  vi.spyOn(api, 'book').mockResolvedValue(record(['EPUB', 'MOBI', 'PDF']));
  render(Detail, props);
  const user = userEvent.setup();
  const read = await main();
  expect(read.textContent?.trim()).toBe('Lire · EPUB');
  triangle()!.focus();
  await user.keyboard('{Enter}');
  const items = screen.getAllByRole('menuitemradio');
  expect(items.map((item) => item.getAttribute('aria-checked'))).toEqual(['true', 'false']);
  await user.keyboard('{Escape}');
  expect(screen.queryByRole('menu')).toBeNull();
  // The record stays.
  expect(props.onClose).not.toHaveBeenCalled();

  await user.keyboard('{Enter}{ArrowDown}{Enter}');
  expect(onRead).not.toHaveBeenCalled();
  expect((await main()).getAttribute('aria-label')).toBe('Lire, PDF');
  await user.click(await main());
  expect(onRead).toHaveBeenCalledWith('a', 'PDF', undefined);
});

it.each([
  ['the one read last', ['EPUB', 'PDF'], 'PDF', undefined, 'Lire · PDF'],
  ['the first one once the last was removed', ['CBZ', 'EPUB'], 'PDF', undefined, 'Lire · CBZ'],
  ['the one that was just closed', ['EPUB', 'PDF'], 'EPUB', 'PDF', 'Lire · PDF'],
])('starts with %s', async (_, formats, last, justRead, shown) => {
  vi.spyOn(api, 'book').mockResolvedValue(record(formats, last));
  render(Detail, { ...props, justRead });
  expect((await main()).textContent?.trim()).toBe(shown);
});

it('has nothing to choose with a single format to read', async () => {
  vi.spyOn(api, 'book').mockResolvedValue(record(['EPUB', 'MOBI'], 'EPUB'));
  render(Detail, props);
  expect((await main()).textContent?.trim()).toBe('Lire');
  expect(triangle()).toBeNull();
});

it('forgets the choice when another book is shown', async () => {
  vi.spyOn(api, 'book').mockImplementation(async (id) => record(['EPUB', 'PDF'], null, id));
  const { rerender } = render(Detail, props);
  const user = userEvent.setup();
  await main();
  await user.click(triangle()!);
  await user.click(screen.getByRole('menuitemradio', { name: 'PDF' }));
  expect((await main()).textContent?.trim()).toBe('Lire · PDF');
  await rerender({ ...props, bookId: 'b' });
  await vi.waitFor(async () => expect((await main()).textContent?.trim()).toBe('Lire · EPUB'));
});

it('does not open a protected book for Kindle, and says why', async () => {
  const book = record(['AZW3', 'PDF']);
  book.formats[0].unreadable = 'protected';
  vi.spyOn(api, 'book').mockResolvedValue(book);
  render(Detail, props);
  expect((await main()).textContent?.trim()).toBe('Lire');
  await userEvent.setup().click(await main());
  expect(onRead).toHaveBeenCalledWith('a', 'PDF', undefined);
  screen.getByText(/^Protégé par son vendeur/);
});
