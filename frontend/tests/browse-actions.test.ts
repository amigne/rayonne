// What an action on many documents is about: those that are on screen.
import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Browse from '../src/components/Browse.svelte';
import { api } from '../src/lib/api';
import { browse, noFilters } from '../src/lib/browse.svelte';
import { messages } from '../src/lib/i18n';
import { moves } from '../src/lib/moves.svelte';
import { notices } from '../src/lib/notices.svelte';

const fr = messages.fr;
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>('button', { name });
const book = (id: string, title: string) => ({
  id,
  library_id: 'l1',
  type: 'book',
  title,
  authors: [],
  series: null,
  series_index: 1,
  issue: null,
  tags: [],
  languages: [],
  publisher: null,
  published: null,
  added: '2026-01-01T00:00:00Z',
  formats: ['EPUB'],
  pages: null,
  has_cover: false,
  cover_color: null,
  status: 'unread',
  rating: null,
  to_check: true,
});
const library = (id: string, name: string) => ({ id, name, role: 'admin' });
const list = vi.fn<() => Promise<unknown>>();
const found = { books: [book('a', 'Emma'), book('b', 'Persuasion')], total: 2, to_check: 2 };

beforeEach(() => {
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.reject(new TypeError('offline'))),
  );
  vi.stubGlobal(
    'ResizeObserver',
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.stubGlobal('scrollTo', () => {});
  Object.assign(browse, { libraries: [], catalogue: '', query: '', filters: noFilters() });
  browse.mode = 'grid';
  list.mockReset().mockResolvedValue(found);
  vi.spyOn(api, 'books').mockImplementation(list as never);
  vi.spyOn(api, 'libraries').mockResolvedValue({
    libraries: [library('l1', 'Novels'), library('l2', 'Comics')],
  } as never);
  vi.spyOn(api, 'catalogues').mockResolvedValue({ catalogues: [] });
  vi.spyOn(api, 'display').mockResolvedValue({ display: null } as never);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function open(covered = false) {
  const user = userEvent.setup();
  const nothing = vi.fn();
  render(Browse, {
    onOpen: nothing,
    onRead: nothing,
    user: { id: 'u', email: 'me@example.org' } as never,
    onAdmin: nothing,
    onLogout: nothing,
    onPreferences: nothing,
    onShowHidden: nothing,
    covered,
  });
  await screen.findAllByText(/2 documents/);
  return user;
}
async function manage(user: ReturnType<typeof userEvent.setup>): Promise<string[]> {
  await user.click(button(fr.manage));
  return screen.getAllByRole('menuitem').map((item) => item.textContent!.trim());
}

it('does not offer to change documents that could not be loaded', async () => {
  const user = await open();
  expect(await manage(user)).toEqual(expect.arrayContaining([fr.change_type, fr.check_all]));
  await user.keyboard('{Escape}');
  list.mockRejectedValue(new TypeError('Failed to fetch'));
  browse.filters = { ...noFilters(), type: ['book'] };
  await waitFor(() => expect(screen.queryAllByRole('alert')).not.toEqual([]));
  const items = await manage(user);
  expect(items).not.toContain(fr.change_type);
  expect(items).not.toContain(fr.check_all);
  await user.keyboard('{Escape}');
  list.mockResolvedValue({ ...found, total: 1 });
  browse.filters = noFilters();
  await waitFor(async () => expect(await manage(user)).toContain(fr.change_type));
});

it('forgets the choice that the carousel hides', async () => {
  const user = await open();
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.select_books }));
  await user.click(button(/Emma/));
  await user.click(button(fr.choose_actions));
  await user.click(screen.getByRole('menuitem', { name: fr.change_type }));
  expect(screen.getByRole('dialog').textContent).toContain(fr.change_type_chosen);
  await user.keyboard('{Escape}');
  browse.mode = 'carousel';
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.change_type }));
  expect(screen.getByRole('dialog').textContent).toContain(fr.change_type_shown);
});

it('keeps what a dialog is about when the choice changes below it', async () => {
  const cleaning = vi.spyOn(api, 'startCleaning').mockResolvedValue(undefined as never);
  vi.spyOn(api, 'cleaning').mockResolvedValue({ enabled: true, run: null } as never);
  vi.spyOn(api, 'cleaningLog').mockResolvedValue({ files: [], more: false } as never);
  // The chosen book is no longer in the list.
  const kept = vi.spyOn(api, 'keptBooks').mockResolvedValue({ books: [] });
  const user = await open();
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.select_books }));
  await user.click(button(/Emma/));
  await user.click(button(fr.choose_actions));
  await user.click(screen.getByRole('menuitem', { name: fr.cleaning }));
  await screen.findByRole('button', { name: fr.cleaning_chosen });
  browse.filters = { ...noFilters(), type: ['book'] };
  await waitFor(() => expect(kept).toHaveBeenCalled());
  await new Promise((over) => setTimeout(over, 50));
  await user.click(screen.getByRole('button', { name: fr.cleaning_chosen }));
  await waitFor(() => expect(cleaning).toHaveBeenCalledOnce());
  expect(cleaning.mock.calls[0]).toContainEqual(['a']);
});

it('cleans the results of a search, not a choice that they hide', async () => {
  const cleaning = vi.spyOn(api, 'startCleaning').mockResolvedValue(undefined as never);
  vi.spyOn(api, 'cleaning').mockResolvedValue({ enabled: true, run: null } as never);
  vi.spyOn(api, 'cleaningLog').mockResolvedValue({ files: [], more: false } as never);
  vi.spyOn(api, 'search').mockResolvedValue({
    results: [{ ...book('b', 'Persuasion'), library: 'Novels', passages: [] }],
  } as never);
  const user = await open();
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.select_books }));
  await user.click(button(/Emma/));
  browse.query = 'persuasion';
  await waitFor(() => expect(screen.queryByText(/2 documents/)).toBeNull());
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.cleaning }));
  await user.click(await screen.findByRole('button', { name: fr.cleaning_chosen }));
  await waitFor(() => expect(cleaning).toHaveBeenCalledOnce());
  expect(cleaning.mock.calls[0]).toContainEqual(['b']);
});

it('closes the members of a library with it', async () => {
  vi.spyOn(api, 'members').mockResolvedValue({ members: [] } as never);
  const user = await open();
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.share_access }));
  expect(within(screen.getByRole('dialog')).queryByText(fr.share_library)).not.toBeNull();
  browse.libraries = ['l2'];
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
});

it.each([true, false])('the key that deletes acts on what is on screen (%s)', async (covered) => {
  const trash = vi.spyOn(moves, 'trash').mockResolvedValue();
  const user = await open(covered);
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.select_books }));
  await user.click(button(/Emma/));
  (document.activeElement as HTMLElement).blur();
  await user.keyboard('{Delete}');
  expect(trash).toHaveBeenCalledTimes(covered ? 0 : 1);
});

it('tells what failed in an upload whose message was closed', async () => {
  let refuse: (why: unknown) => void = () => {};
  vi.spyOn(api, 'uploadBook').mockReturnValue(new Promise((_, no) => (refuse = no)));
  notices.clear();
  await open();
  const drop = new Event('drop', { bubbles: true, cancelable: true });
  const file = new File(['x'], 'emma.epub');
  const items = [{ kind: 'file', getAsFile: () => file, webkitGetAsEntry: () => null }];
  Object.assign(drop, { dataTransfer: { types: ['Files'], items } });
  document.querySelector('[data-drop=l1]')!.dispatchEvent(drop);
  await waitFor(() => expect(notices.list).toHaveLength(1));
  notices.close(notices.list[0]!.id);
  refuse(new TypeError('Failed to fetch'));
  await waitFor(() => expect(notices.list[0]?.upload?.failed).toBe(1));
});

it('numbers all the chosen books, also those that left the filters', async () => {
  vi.spyOn(api, 'sharedValues').mockResolvedValue({
    total: 1,
    names: {},
    values: {},
    columns: [],
  } as never);
  const kept = vi.spyOn(api, 'keptBooks').mockResolvedValue({ books: ['a'] });
  const change = vi.spyOn(api, 'editTogether').mockRejectedValue(new TypeError('offline'));
  const user = await open();
  browse.filters = { ...noFilters(), type: ['book'] };
  await manage(user);
  await user.click(screen.getByRole('menuitem', { name: fr.select_books }));
  await user.click(button(/Emma/));
  await user.click(button(fr.choose_actions));
  await user.click(screen.getByRole('menuitem', { name: fr.edit_metadata }));
  await user.click(await screen.findByLabelText(fr.edit_numbers));
  await user.click(button(fr.edit_review));
  kept.mockClear();
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: /1 document/ }));
  await waitFor(() => expect(change).toHaveBeenCalledOnce());
  expect(kept.mock.calls[0]).toEqual([
    'l1',
    [
      ['sort', 'title'],
      ['order', 'asc'],
    ],
    ['a'],
  ]);
});
