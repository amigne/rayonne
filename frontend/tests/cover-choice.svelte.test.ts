import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import CoverChoice from '../src/components/CoverChoice.svelte';
import * as client from '../src/lib/api';
import { areSame, isSmall } from '../src/lib/cover-images';
import { messages } from '../src/lib/i18n';

const { api } = client;
const fr = messages.fr;
const text = (key: string, format: string): string => fr[key].replace('{format}', format);

const open = { id: 'open_library', name: 'Open Library', server: 's', languages: [], covers: true };
const without = { id: 'bnf', name: 'BnF', server: 's', languages: [], covers: false };
const book = (sources: unknown[] = []) =>
  ({
    id: 'b',
    title: 'Emma',
    authors: ['Jane'],
    languages: ['fra'],
    has_cover: false,
    sources,
  }) as never;

beforeEach(() => {
  let made = 0;
  URL.createObjectURL = vi.fn(() => `blob:${++made}`);
  URL.revokeObjectURL = vi.fn();
  // What is drawn has the content of what was read.
  vi.stubGlobal('createImageBitmap', async (file: Blob) => {
    if ((await file.text()) === 'damaged') throw new Error('damaged');
    return { width: 600, height: 800 };
  });
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({
    fillRect: vi.fn(),
    drawImage: vi.fn(),
  } as never);
  vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((done) =>
    done(new Blob(['drawn'])),
  );
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function show(images: client.ImageInside[], sources: unknown[] = []) {
  vi.spyOn(api, 'coversInside').mockResolvedValue({ images });
  const props = $state({ book: book(sources), cover: null as Blob | null, busy: false });
  render(CoverChoice, { props });
  return props;
}

it('offers the images of the files, and keeps the present cover until one is chosen', async () => {
  const props = show([
    { format: 'EPUB', places: ['named', 'first_image'], image: btoa('one') },
    { format: 'PDF', places: ['first_page'], image: btoa('two') },
  ]);
  const user = userEvent.setup();
  const both = `${text('cover_named', 'EPUB')} · ${text('cover_first_image', 'EPUB')}`;
  await screen.findByRole('radio', { name: both });
  const page = await screen.findByRole('radio', { name: text('cover_first_page', 'PDF') });
  const current = screen.getByRole<HTMLInputElement>('radio', { name: fr.cover_current });
  expect(current.checked).toBe(true);
  expect(props.cover).toBeNull();
  await user.click(page);
  expect(await props.cover!.text()).toBe('two');
  await user.click(current);
  expect(props.cover).toBeNull();
  // No source can give one.
  expect(screen.queryByRole('button', { name: fr.cover_search })).toBeNull();
});

it('only asks the sources when someone wants it', async () => {
  show([], [open, without]);
  const ask = vi.spyOn(api, 'proposals').mockResolvedValue({ cover: 'open_library/1' } as never);
  const image = vi.spyOn(client, 'authBlob').mockResolvedValue(new Blob(['cover']));
  await waitFor(() => expect(screen.queryByText(fr.cover_reading)).toBeNull());
  expect(ask).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole('button', { name: fr.cover_search }));
  await screen.findByRole('radio', { name: 'Open Library' });
  expect(ask).toHaveBeenCalledOnce();
  expect(image).toHaveBeenCalledWith('/books/b/proposals/covers/open_library/1');
});

it('says when the sources have none', async () => {
  show([], [open]);
  vi.spyOn(api, 'proposals').mockResolvedValue({ cover: null } as never);
  await userEvent.click(screen.getByRole('button', { name: fr.cover_search }));
  await screen.findByText(fr.cover_not_found);
});

it('takes an image from an address, or tells why not', async () => {
  const props = show([]);
  const user = userEvent.setup();
  const refused = new client.ApiError(400, 'too large', 'image_too_large');
  const get = vi.spyOn(api, 'coverAt').mockRejectedValueOnce(refused);
  const field = screen.getByRole('textbox', { name: fr.cover_address });
  await user.type(field, 'https://books.example/a.jpg{Enter}');
  await screen.findByText(fr.rejected_image_too_large);
  expect(props.cover).toBeNull();
  get.mockResolvedValue(new Blob(['far']));
  await user.click(screen.getByRole('button', { name: fr.cover_address_use }));
  const own = await screen.findByRole<HTMLInputElement>('radio', { name: fr.new_cover });
  expect(own.checked).toBe(true);
  expect(await props.cover!.text()).toBe('far');
  expect(get).toHaveBeenLastCalledWith('b', 'https://books.example/a.jpg');
});

it('takes a dropped image, that the page below never gets', async () => {
  const props = show([]);
  const below = vi.fn();
  window.addEventListener('drop', below);
  const zone = screen.getByRole('group', { name: fr.cover_choice });
  const drop = (content: string) => {
    const file = new File([content], 'a.png', { type: 'image/png' });
    const items = [{ kind: 'file', getAsFile: () => file }];
    return fireEvent.drop(zone, { dataTransfer: { items, getData: () => '' } });
  };
  await drop('fine');
  await screen.findByRole('radio', { name: fr.new_cover });
  expect(await props.cover!.text()).toBe('drawn');
  await drop('damaged');
  await screen.findByText(fr.cover_unreadable);
  // The former one stays.
  expect(props.cover).not.toBeNull();
  expect(below).not.toHaveBeenCalled();
  window.removeEventListener('drop', below);
});

it('knows small images, and those that are the same', async () => {
  expect([isSmall(200, 300), isSmall(600, 800)]).toEqual([true, false]);
  expect(await areSame(new Blob(['a']), new Blob(['a']))).toBe(true);
  expect(await areSame(new Blob(['a']), new Blob(['b']))).toBe(false);
});
