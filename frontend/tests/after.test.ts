// What dialogs and lists do after an answer, or when someone else was faster.
import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import BookFilters from '../src/components/BookFilters.svelte';
import CheckBook from '../src/components/CheckBook.svelte';
import CoverChoice from '../src/components/CoverChoice.svelte';
import Detail from '../src/components/Detail.svelte';
import EditBooksDialog from '../src/components/EditBooksDialog.svelte';
import ExportCalibreDialog from '../src/components/ExportCalibreDialog.svelte';
import LibraryMembers from '../src/components/LibraryMembers.svelte';
import Origins from '../src/components/Origins.svelte';
import ProposalsDialog from '../src/components/ProposalsDialog.svelte';
import ReviewDialog from '../src/components/ReviewDialog.svelte';
import TrashDialog from '../src/components/TrashDialog.svelte';
import ViewPicker from '../src/components/ViewPicker.svelte';
import { api, ApiError, type BookRecord } from '../src/lib/api';
import { coverReplaced, coversReplaced, coverVersion } from '../src/lib/books.svelte';
import { browse, currentView, noFilters } from '../src/lib/browse.svelte';
import { messages } from '../src/lib/i18n';
import { moves } from '../src/lib/moves.svelte';

const fr = messages.fr;
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>('button', { name });
const refused = (code: string) => new ApiError(400, code, code);
const record = (id: string, more: object = {}): BookRecord =>
  ({
    id,
    library_id: 'l',
    library: 'Novels',
    type: 'book',
    title: `Book ${id}`,
    authors: ['Ada'],
    roles: {},
    issue: {},
    series: null,
    series_index: 1,
    tags: [],
    languages: [],
    identifiers: [],
    formats: [],
    custom: [],
    custom_columns: [],
    sources: [{ id: 'bnf', name: 'BnF', server: 'bnf.fr', languages: [] }],
    completion: { state: 'done', origins: {}, doubts: [] },
    ...more,
  }) as unknown as BookRecord;

beforeEach(() => {
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.reject(new TypeError('offline'))),
  );
  vi.spyOn(api, 'suggestions').mockResolvedValue({ values: [] });
  Element.prototype.scrollIntoView = () => {};
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  Object.assign(browse, { libraries: [], filters: noFilters() });
});

describe('the trash', () => {
  const trashed = (id: string) => ({
    id,
    type: 'book',
    title: `Book ${id}`,
    issue: null,
    authors: [],
    deleted_at: '2027-01-01T00:00:00Z',
  });
  const open = () =>
    render(TrashDialog, { libraryId: 'l', canPurge: true, onClose: vi.fn(), onRestored: vi.fn() });
  const line = (id: string) => screen.queryByText(`Book ${id}`)?.closest('li');

  it('keeps the focus in its list, and asks for what follows the last book', async () => {
    const user = userEvent.setup();
    const load = vi.spyOn(api, 'trash').mockResolvedValueOnce({
      books: [trashed('a'), trashed('b')],
      next: 'after b',
    } as never);
    vi.spyOn(api, 'purgeBook').mockResolvedValue(undefined);
    open();
    await waitFor(() => expect(line('a')).toBeTruthy());
    const purge = () => within(line('a')!).getByRole('button', { name: `${fr.purge}…` });
    await user.click(purge());
    await waitFor(() => expect(document.activeElement).toBe(button(fr.cancel)));
    await user.keyboard('{Enter}');
    await waitFor(() => expect(document.activeElement).toBe(purge()));
    await user.keyboard('{Enter}');
    await user.click(button(fr.purge));
    await waitFor(() => expect(line('a')).toBeFalsy());
    await waitFor(() => expect(line('b')!.contains(document.activeElement)).toBe(true));

    load.mockResolvedValueOnce({ books: [trashed('b'), trashed('c')], next: null } as never);
    await user.click(button(fr.show_more));
    await waitFor(() => expect(line('c')).toBeTruthy());
    expect(load).toHaveBeenLastCalledWith('l', 'after b');
    expect(screen.getAllByText('Book b')).toHaveLength(1);
  });

  it('forgets a book that is no longer there', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'trash').mockResolvedValue({ books: [trashed('a')], next: null } as never);
    vi.spyOn(api, 'restoreBook').mockRejectedValue(refused('not_in_trash'));
    open();
    await waitFor(() => expect(line('a')).toBeTruthy());
    await user.click(button(fr.restore));
    await waitFor(() => expect(line('a')).toBeFalsy());
    expect(screen.getByRole('alert').textContent).toBe(fr.rejected_not_in_trash);
  });
});

it('the members keep the focus when the access of one is taken away', async () => {
  const user = userEvent.setup();
  const member = (id: string) => ({
    id,
    email: `${id}@example.org`,
    role: 'read',
    can_download: false,
    active: true,
  });
  vi.spyOn(api, 'members').mockResolvedValue({ members: [member('a'), member('b')] } as never);
  vi.spyOn(api, 'removeMember').mockResolvedValue(undefined as never);
  render(LibraryMembers, { libraryId: 'l' });
  const ask = async (i: number) =>
    (await screen.findAllByRole('button', { name: `${fr.remove_access}…` }))[i]!;
  await user.click(await ask(1));
  await waitFor(() => expect(document.activeElement).toBe(button(fr.cancel)));
  await user.keyboard('{Enter}');
  const second = await ask(1);
  await waitFor(() => expect(document.activeElement).toBe(second));
  await user.click(second);
  await user.click(button(fr.remove_access));
  await waitFor(() => expect(screen.queryByText('b@example.org')).toBeNull());
  const first = await ask(0);
  await waitFor(() => expect(document.activeElement).toBe(first));
});

describe('the review', () => {
  const answers = {
    answers: { bnf: { matched: null, cover: null, proposals: { publisher: 'House' } } },
    model: null,
  };
  it('goes past a book that is gone, and saves each one once', async () => {
    const user = userEvent.setup();
    const books = ['a', 'b', 'c'].map((id) => ({ id, title: `Book ${id}` }));
    vi.spyOn(api, 'reviewQueue')
      .mockResolvedValueOnce({ books } as never)
      .mockResolvedValue({ books: [] } as never);
    vi.spyOn(api, 'book').mockImplementation(async (id) => {
      if (id === 'b') throw refused('book_not_found');
      return record(id);
    });
    vi.spyOn(api, 'keptProposals').mockResolvedValue(answers as never);
    let go = () => {};
    const reviewed = vi
      .spyOn(api, 'reviewed')
      .mockImplementation(() => new Promise((yes) => (go = () => yes(undefined as never))));
    const edit = vi.spyOn(api, 'editBook').mockResolvedValue(undefined);
    render(ReviewDialog, { libraryId: 'l', onClose: vi.fn() });
    await screen.findByRole('heading', { name: 'Book a' });
    const cover = coverVersion('a');
    await user.click(screen.getByRole('radio', { name: 'House' }));
    const save = button(new RegExp(fr.review_save));
    await user.click(save);
    await waitFor(() => expect(reviewed).toHaveBeenCalledOnce());
    // Its answer is still awaited.
    expect(save.disabled).toBe(true);
    await user.click(save);
    expect(edit).toHaveBeenCalledOnce();
    expect(coverVersion('a')).not.toBe(cover);
    go();
    await screen.findByRole('heading', { name: 'Book c' });
    await waitFor(() => {
      const now = document.activeElement!;
      expect(now.contains(screen.getByRole('heading', { name: 'Book c' }))).toBe(true);
      expect(now).not.toBe(document.body);
    });
  });
});

it('a new search asks before it forgets what was chosen', async () => {
  const user = userEvent.setup();
  const answer = { matched: null, cover: null, proposals: { publisher: 'House' } };
  const ask = vi.spyOn(api, 'proposals').mockResolvedValue(answer as never);
  render(ProposalsDialog, { book: record('a'), onClose: vi.fn(), onSaved: vi.fn() } as never);
  await user.click(button(fr.src_ask));
  await user.click(await screen.findByRole('radio', { name: 'House' }));
  await user.click(button(fr.src_ask));
  const question = within(screen.getByRole('dialog', { name: fr.unsaved }));
  expect(ask).toHaveBeenCalledOnce();
  await user.click(question.getByRole('button', { name: fr.unsaved_discard }));
  await waitFor(() => expect(ask).toHaveBeenCalledTimes(2));
  expect(screen.queryByRole('dialog', { name: fr.unsaved })).toBeNull();
});

it('the present cover cancels another one that is still coming', async () => {
  const user = userEvent.setup();
  vi.spyOn(api, 'coversInside').mockResolvedValue({ images: [] });
  let come: (image: Blob) => void = () => {};
  vi.spyOn(api, 'coverAt').mockReturnValue(new Promise((yes) => (come = yes)));
  URL.createObjectURL = () => 'blob:';
  render(CoverChoice, { book: record('a'), cover: null, busy: false });
  await user.type(screen.getByLabelText(fr.cover_address), 'https://example.org/a.png{Enter}');
  await user.click(screen.getByRole('radio', { name: fr.cover_current }));
  come(new Blob(['late']));
  await new Promise((over) => setTimeout(over, 20));
  expect(screen.queryByRole('radio', { name: fr.new_cover })).toBeNull();
  expect(screen.getByRole<HTMLInputElement>('radio').checked).toBe(true);
});

it('the next book to check is one that this person can correct', async () => {
  const user = userEvent.setup();
  const doubts = [{ field: 'title', reason: 'disagree', choices: [] }];
  const book = record('a', { completion: { state: 'done', origins: {}, doubts } });
  browse.libraries = ['read', 'l'];
  vi.spyOn(api, 'libraries').mockResolvedValue({
    libraries: [
      { id: 'read', name: 'Read', role: 'read' },
      { id: 'l', name: 'Novels', role: 'read_write' },
    ],
  } as never);
  const list = vi.spyOn(api, 'books').mockResolvedValue({ books: [{ id: 'b' }] } as never);
  vi.spyOn(api, 'confirmBook').mockResolvedValue({});
  const onOpen = vi.fn();
  render(CheckBook, { book, onDone: vi.fn(), onOpen });
  await user.click(button(fr.check_confirm_next));
  await waitFor(() => expect(onOpen).toHaveBeenCalledWith('b'));
  expect(list.mock.calls[0]![0]).toEqual(['l']);
});

it('a record shows what a change of many books did to it', async () => {
  let publisher = 'Before';
  vi.spyOn(api, 'book').mockImplementation(async (id) => record(id, { publisher }));
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {} }));
  Element.prototype.animate ??= (() => ({ cancel() {}, finished: Promise.resolve() })) as never;
  const nothing = vi.fn();
  render(Detail, {
    bookId: 'a',
    onRead: nothing,
    onClose: nothing,
    onChanged: nothing,
    onOpen: nothing,
    onPublication: nothing,
  });
  await screen.findByText('Before');
  publisher = 'After';
  moves.changed();
  await screen.findByText('After');
});

it('the cover from before is shown once a completion is undone', async () => {
  const user = userEvent.setup();
  const completion = { state: 'done', origins: {}, doubts: [], pages: {}, can_undo: true };
  vi.spyOn(api, 'undoCompletion').mockResolvedValue(undefined as never);
  const onUndone = vi.fn(coverReplaced);
  const before = coverVersion('a');
  render(Origins, { book: record('a', { completion, can_write: true }), onUndone });
  await user.click(screen.getByText(fr.completion_undo));
  await waitFor(() => expect(onUndone).toHaveBeenCalledWith('a'));
  expect(coverVersion('a')).not.toBe(before);
  const other = coverVersion('b');
  coversReplaced();
  expect(coverVersion('b')).not.toBe(other);
});

it('two columns of the same name do not stop the summary of a change', async () => {
  const user = userEvent.setup();
  const column = (label: string) => ({
    label,
    name: 'Shelf',
    datatype: 'text',
    is_multiple: false,
    choices: null,
  });
  const shared = { total: 2, names: {}, values: {}, columns: [column('one'), column('two')] };
  vi.spyOn(api, 'sharedValues').mockResolvedValue(shared as never);
  render(EditBooksDialog, {
    libraryId: 'l',
    chosen: ['a', 'b'],
    inOrder: async () => [],
    onClose: vi.fn(),
    onStarted: vi.fn(),
  });
  for (const mode of await screen.findAllByRole('combobox', { name: 'Shelf' })) {
    await user.selectOptions(mode, 'empty');
  }
  await user.click(button(fr.edit_review));
  expect(await screen.findAllByText('Shelf')).toHaveLength(2);
});

it('a date of a filter has a year of four digits', async () => {
  browse.filters = { ...noFilters(), from: '2024-01-01' };
  render(BookFilters, { libraries: ['l'], present: [], toCheck: 3 });
  const user = userEvent.setup();
  await user.click(button(/2024/));
  const from = await screen.findByLabelText<HTMLInputElement>(fr.added_from);
  expect(from.max).toBe('9999-12-31');
  from.value = '12024-01-01';
  from.dispatchEvent(new Event('input', { bubbles: true }));
  expect(browse.filters.from).toBe('2024-01-01');
  // Not only a colour tells that it is set.
  const chip = button(new RegExp(`^(✓ )?${fr.to_check}`));
  expect(chip.textContent).not.toContain('✓');
  await user.click(chip);
  expect(chip.textContent).toContain('✓');
});

it('deleting a view leaves the one on screen', async () => {
  const user = userEvent.setup();
  const settings = currentView();
  const other = { ...settings, mode: 'list' as const };
  const shown = { id: 'b', name: 'Shown', settings };
  const views = vi.spyOn(api, 'views').mockResolvedValue({
    views: [{ id: 'a', name: 'Other', settings: other }, shown],
  });
  vi.spyOn(api, 'deleteView').mockResolvedValue(undefined);
  render(ViewPicker, { onShow: vi.fn() });
  const select = screen.getByRole<HTMLSelectElement>('combobox');
  await waitFor(() => expect(select.value).toBe('b'));
  await user.selectOptions(select, 'manage');
  views.mockResolvedValue({ views: [shown] });
  await user.click(button('Supprimer Other'));
  const sure = within(screen.getByRole('dialog', { name: fr.view_delete }));
  await user.click(sure.getByRole('button', { name: fr.delete }));
  await waitFor(() => expect(screen.queryByRole('option', { name: 'Other' })).toBeNull());
  expect(select.value).toBe('b');
});

describe('an export', () => {
  const state = { books: 0, total: 2, bytes: 0, missing_count: 0, missing: [] };
  const open = async (now: () => unknown) => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    const ready = { ticket: 't', url: '/api/exports/t' };
    vi.spyOn(api, 'exportCalibre').mockResolvedValue(ready as never);
    vi.spyOn(api, 'exportState').mockImplementation(async () => now() as never);
    const followed = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    render(ExportCalibreDialog, { libraryId: 'l', onClose: vi.fn() });
    await user.click(button(fr.export_download));
    return { user, followed };
  };

  it('tells when the browser did not follow the link, and tries again', async () => {
    let now: object = { ...state, state: 'ready' };
    const { user, followed } = await open(() => now);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(screen.queryByText(fr.export_waiting)).toBeNull();
    await vi.advanceTimersByTimeAsync(12_000);
    screen.getByText(fr.export_waiting);
    await user.click(button(fr.part_retry));
    expect(followed).toHaveBeenCalledTimes(2);
    expect(api.exportCalibre).toHaveBeenCalledOnce();
    now = { ...state, state: 'running' };
    await vi.advanceTimersByTimeAsync(20_000);
    screen.getByText(fr.export_running);
  });

  it('is over with its link', async () => {
    await open(() => {
      throw refused('export_expired');
    });
    await vi.advanceTimersByTimeAsync(2_000);
    expect(screen.getByRole('alert').textContent).toBe(fr.rejected_export_expired);
    expect(screen.queryByText(fr.export_running)).toBeNull();
    expect(button(fr.export_download).disabled).toBe(false);
  });

  it('says that it was too slow', async () => {
    await open(() => ({ ...state, state: 'failed', slow: true }));
    await vi.advanceTimersByTimeAsync(2_000);
    expect(screen.getByRole('alert').textContent).toBe(fr.export_slow);
  });
});
