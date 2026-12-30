// A dialog can be closed when the answer is late: it then closes no other, and tells its failure.
import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import AccountList from '../src/components/AccountList.svelte';
import ArticlesDialog from '../src/components/ArticlesDialog.svelte';
import CatalogueDialog from '../src/components/CatalogueDialog.svelte';
import CompletionDialog from '../src/components/CompletionDialog.svelte';
import ConfirmDialog from '../src/components/ConfirmDialog.svelte';
import ImportCalibreDialog from '../src/components/ImportCalibreDialog.svelte';
import IndexDialog from '../src/components/IndexDialog.svelte';
import LibraryMembers from '../src/components/LibraryMembers.svelte';
import NamesDialog from '../src/components/NamesDialog.svelte';
import NewLibraryDialog from '../src/components/NewLibraryDialog.svelte';
import ScansDialog from '../src/components/ScansDialog.svelte';
import TrashDialog from '../src/components/TrashDialog.svelte';
import TypeDialog from '../src/components/TypeDialog.svelte';
import ViewPicker from '../src/components/ViewPicker.svelte';
import WaitingInvitations from '../src/components/WaitingInvitations.svelte';
import { api } from '../src/lib/api';
import { messages } from '../src/lib/i18n';
import { notices } from '../src/lib/notices.svelte';

const fr = messages.fr;
const down = new TypeError('Failed to fetch');
const button = (name: string | RegExp) => screen.getByRole('button', { name });
let answer: (value: unknown) => void;
let refuse: (reason: unknown) => void;
/** An answer that comes when the test wants it. */
const late = () => new Promise<never>((yes, no) => ([answer, refuse] = [yes as typeof answer, no]));
let user: ReturnType<typeof userEvent.setup>;

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  notices.clear();
});

const many = { libraryId: 'l', filters: [], chosen: null, total: 2, onClose: vi.fn() };
const cases = {
  articles: async (onSaved: () => void) => {
    vi.spyOn(api, 'saveArticles').mockReturnValue(late());
    const articles = [{ title: 'One', authors: [], section: null, page: null }];
    const shown = render(ArticlesDialog, {
      bookId: 'b',
      articles: articles as never,
      onClose: vi.fn(),
      onSaved,
    });
    await user.click(button(fr.save));
    return shown;
  },
  new_catalogue: async (onSaved: () => void) => {
    vi.spyOn(api, 'saveCatalogue').mockReturnValue(late());
    const libraries = [{ id: 'l', name: 'Essays' }] as never;
    const props = { libraries, onClose: vi.fn(), onShow: vi.fn(), onSaved };
    const shown = render(CatalogueDialog, props);
    await user.click(screen.getByLabelText('Essays'));
    await user.type(screen.getByRole('textbox'), 'All');
    await user.click(button(fr.save));
    return shown;
  },
  change_type: async (onChanged: () => void) => {
    vi.spyOn(api, 'changeTypes').mockReturnValue(late());
    const shown = render(TypeDialog, { ...many, onChanged });
    await user.click(screen.getByLabelText(fr.type_comic));
    await user.click(button(fr.save));
    return shown;
  },
  check_all: async (onChanged: () => void) => {
    vi.spyOn(api, 'confirmBooks').mockReturnValue(late());
    const shown = render(ConfirmDialog, { ...many, onChanged });
    await user.click(button(fr.check_confirm));
    return shown;
  },
};
/** Those that say nothing of what they did to what opened them. */
const quiet = {
  scans: async () => {
    const state = {
      enabled: false,
      engine: { languages: ['fra'] },
      waiting: 0,
      left: 0,
      files: 0,
      pages: { done: 0, total: 0 },
      copies: { files: 0, size: 0 },
      problems: [],
    };
    vi.spyOn(api, 'scans').mockResolvedValue(state as never);
    vi.spyOn(api, 'setScans').mockReturnValue(late());
    const shown = render(ScansDialog, many);
    await user.click(await screen.findByRole('checkbox', { name: fr.scans_enabled }));
    return shown;
  },
  names_title: async () => {
    const none = { groups: [], total: 0 };
    const found = { authors: none, series: none, publishers: none, tags: none };
    vi.spyOn(api, 'duplicates').mockResolvedValue({
      ...found,
      authors: {
        groups: [
          [
            { name: 'Ann', books: 1 },
            { name: 'ann', books: 1 },
          ],
        ],
        total: 1,
      },
    } as never);
    vi.spyOn(api, 'distinctNames').mockReturnValue(late());
    const shown = render(NamesDialog, { ...many, onChanged: vi.fn() });
    await user.click(await screen.findByRole('button', { name: fr.names_distinct }));
    return shown;
  },
  trash: async () => {
    const books = [{ id: 'b', title: 'One', authors: [], deleted_at: '2026-12-30T00:00:00Z' }];
    vi.spyOn(api, 'trash').mockResolvedValue({ books } as never);
    vi.spyOn(api, 'restoreBook').mockReturnValue(late());
    const shown = render(TrashDialog, { ...many, canPurge: false, onRestored: vi.fn() });
    await user.click(await screen.findByRole('button', { name: new RegExp(fr.restore) }));
    return shown;
  },
  index: async () => {
    const all = { done: 1, total: 1 };
    const state = { model: 'm', dimensions: 8, passages: true, error: null, failures: [] };
    const counts = { books: all, texts: all, vectors: all, failure_count: 1 };
    const copies = { files: 0, size: 0 };
    vi.spyOn(api, 'indexState').mockResolvedValue({ ...state, ...counts, copies } as never);
    vi.spyOn(api, 'indexLibrary').mockReturnValue(late());
    const shown = render(IndexDialog, many);
    await user.click(await screen.findByRole('button', { name: fr.index_retry }));
    return shown;
  },
  share_library: async () => {
    const one = { id: 'm', email: 'a@example.org', role: 'read', can_download: false };
    vi.spyOn(api, 'members').mockResolvedValue({ members: [{ ...one, active: true }] } as never);
    vi.spyOn(api, 'shareLibrary').mockImplementation(late);
    const shown = render(LibraryMembers, { libraryId: 'l' });
    await screen.findByText('a@example.org');
    await user.click(screen.getAllByRole('checkbox')[0]);
    return shown;
  },
  new_library: async () => {
    vi.spyOn(api, 'createLibrary').mockReturnValue(late());
    const shown = render(NewLibraryDialog, { onClose: vi.fn(), onCreated: vi.fn() });
    await user.type(screen.getByRole('textbox'), 'Essays');
    await user.click(button(fr.create));
    return shown;
  },
};

it.each(Object.keys(quiet) as (keyof typeof quiet)[])(
  'what fails once it is closed is told over the page: %s',
  async (title) => {
    const { unmount } = await quiet[title]();
    unmount();
    refuse(down);
    await waitFor(() => expect(notices.list).toHaveLength(1));
    expect(notices.list[0].text.startsWith(fr[title])).toBe(true);
  },
);

it('a library created late closes no other dialog', async () => {
  vi.spyOn(api, 'createLibrary').mockReturnValue(late());
  const onCreated = vi.fn();
  const { unmount } = render(NewLibraryDialog, { onClose: vi.fn(), onCreated });
  await user.type(screen.getByRole('textbox'), 'Essays');
  await user.click(button(fr.create));
  unmount();
  answer({ id: 'l' });
  await waitFor(() => expect(onCreated).toHaveBeenCalledExactlyOnceWith({ id: 'l' }, false));
});

it('an account changed late leaves its dialog that was opened again', async () => {
  const one = { id: 'a', email: 'a@example.org', name: null, is_global_admin: false, active: true };
  vi.spyOn(api, 'adminUsers').mockResolvedValue({ users: [one] } as never);
  vi.spyOn(api, 'waitingInvitations').mockResolvedValue({ invitations: [] } as never);
  vi.spyOn(api, 'changeAccount').mockImplementation(late);
  render(AccountList, { user: { id: 'me' } as never });
  const open = async () => user.click(await screen.findByRole('button', { name: /a@example/ }));
  await open();
  await user.type(screen.getByLabelText(fr.account_name), 'Ann');
  await user.click(button(fr.save));
  await vi.advanceTimersByTimeAsync(30_000);
  await user.keyboard('{Escape}');
  await user.click(button(fr.unsaved_discard));
  await open();
  answer({});
  await vi.advanceTimersByTimeAsync(100);
  expect(screen.queryByRole('dialog')).not.toBeNull();
});

const titles = Object.keys(cases) as (keyof typeof cases)[];

it.each(titles)('a closed dialog tells its failure over the page: %s', async (title) => {
  const { unmount } = await cases[title](vi.fn());
  unmount();
  refuse(down);
  await waitFor(() => expect(notices.list).toHaveLength(1));
  expect(notices.list[0]).toMatchObject({ error: true });
  expect(notices.list[0].text.startsWith(fr[title])).toBe(true);
});

it.each(titles)('a closed dialog says that it is no longer there: %s', async (title) => {
  const done = vi.fn();
  const { unmount } = await cases[title](done);
  unmount();
  answer({ id: 'c', changed: 2, books: 2 });
  await waitFor(() => expect(done).toHaveBeenCalledOnce());
  expect(done.mock.lastCall!.at(-1)).toBe(false);
});

it('the completion tells its failure too', async () => {
  const state = { enabled: false, ai: null, waiting: 0, comics_in_a_day: null };
  const all = { ...state, sources: [], periodical_sources: [], runs: [] };
  vi.spyOn(api, 'completion').mockResolvedValue(all);
  vi.spyOn(api, 'setCompletion').mockReturnValue(late());
  const { unmount } = render(CompletionDialog, { ...many, onChanged: vi.fn() });
  await user.click(await screen.findByLabelText(fr.completion_enabled));
  unmount();
  refuse(down);
  await waitFor(() => expect(notices.list).toHaveLength(1));
});

it('an import that starts late closes no other dialog', async () => {
  const report = { books: 1, new_books: 1, duplicate_books: 0 };
  const run = vi.spyOn(api, 'importCalibre').mockResolvedValue({ report } as never);
  const [onClose, onStarted] = [vi.fn(), vi.fn()];
  const props = { libraryId: 'l', serverPaths: true, onClose, onStarted, onAccessLeft: vi.fn() };
  for (const works of [true, false]) {
    const { unmount } = render(ImportCalibreDialog, props);
    await user.click(screen.getByRole('tab', { name: fr.import_source_path }));
    await user.type(screen.getByLabelText(new RegExp(fr.calibre_path)), 'books');
    await user.click(button(fr.analyze));
    const confirm = await screen.findByRole('button', { name: fr.confirm_import });
    run.mockReturnValueOnce(late());
    await user.click(confirm);
    unmount();
    if (works) answer({});
    else refuse(down);
    await waitFor(() => expect(works ? onStarted.mock.calls : notices.list).toHaveLength(1));
  }
  expect(onStarted).toHaveBeenCalledOnce();
  expect(onClose).not.toHaveBeenCalled();
});

it('a view saved late leaves the dialog that was opened again', async () => {
  vi.spyOn(api, 'views').mockResolvedValue({ views: [] });
  vi.spyOn(api, 'saveView').mockImplementation(late);
  render(ViewPicker, { onShow: vi.fn() });
  const open = () => user.selectOptions(screen.getByRole('combobox'), 'manage');
  for (const works of [true, false]) {
    await open();
    await user.type(screen.getByLabelText(fr.view_name), 'Novels{Enter}');
    await vi.advanceTimersByTimeAsync(30_000);
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).toBeNull();
    await open();
    if (works) answer({});
    else refuse(down);
    await vi.advanceTimersByTimeAsync(100);
    expect(screen.queryByRole('dialog')).not.toBeNull();
    expect(notices.list).toHaveLength(works ? 0 : 1);
    await user.keyboard('{Escape}');
  }
});

it('an invitation that cannot be cancelled is told, even once its question is closed', async () => {
  const one = { id: 'i', email: 'a@example.org', is_global_admin: false, library: null };
  const more = { role: null, can_download: false, invited_by: null, works: true };
  const invitations = [{ ...one, ...more, expires_at: '2027-01-01T00:00:00Z' }];
  vi.spyOn(api, 'waitingInvitations').mockResolvedValue({ invitations } as never);
  vi.spyOn(api, 'cancelInvitation').mockImplementation(late);
  render(WaitingInvitations);
  await user.click(await screen.findByRole('button', { name: /a@example/ }));
  const question = within(screen.getByRole('dialog'));
  await user.click(question.getByRole('button', { name: fr.invitation_cancel }));
  await user.keyboard('{Escape}');
  expect(screen.queryByRole('dialog')).not.toBeNull();
  await vi.advanceTimersByTimeAsync(30_000);
  await user.keyboard('{Escape}');
  expect(screen.queryByRole('dialog')).toBeNull();
  refuse(down);
  await waitFor(() => expect(notices.list).toHaveLength(1));
  expect(notices.list[0].text).toContain('a@example.org');
});

it('an account that cannot be changed is named once its dialog is closed', async () => {
  const one = { id: 'a', email: 'a@example.org', name: null, is_global_admin: false, active: true };
  vi.spyOn(api, 'adminUsers').mockResolvedValue({ users: [one] } as never);
  vi.spyOn(api, 'waitingInvitations').mockResolvedValue({ invitations: [] } as never);
  vi.spyOn(api, 'changeAccount').mockImplementation(late);
  render(AccountList, { user: { id: 'me' } as never });
  await user.click(await screen.findByRole('button', { name: /a@example/ }));
  await user.type(screen.getByLabelText(fr.account_name), 'Ann');
  await user.click(button(fr.save));
  await vi.advanceTimersByTimeAsync(30_000);
  await user.keyboard('{Escape}');
  // The form has changes, which the request may not have saved.
  await user.click(button(fr.unsaved_discard));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  refuse(down);
  await waitFor(() => expect(notices.list).toHaveLength(1));
  expect(notices.list[0].text).toContain('a@example.org');
});
