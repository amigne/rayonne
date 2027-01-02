// Dialogs stay until their request ends, and tell what became of it.
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent, { type UserEvent } from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import AccountList from '../src/components/AccountList.svelte';
import CompletionDialog from '../src/components/CompletionDialog.svelte';
import EditBookDialog from '../src/components/EditBookDialog.svelte';
import IndexDialog from '../src/components/IndexDialog.svelte';
import Modal from '../src/components/Modal.svelte';
import NamesDialog from '../src/components/NamesDialog.svelte';
import NewLibraryDialog from '../src/components/NewLibraryDialog.svelte';
import ProposalReview from '../src/components/ProposalReview.svelte';
import TrashDialog from '../src/components/TrashDialog.svelte';
import { api, type BookRecord } from '../src/lib/api';
import { messages } from '../src/lib/i18n';
import { html } from './text';

const fr = messages.fr;
const down = new TypeError('Failed to fetch');
const button = (name: string | RegExp) => screen.getByRole<HTMLButtonElement>('button', { name });
/** An answer that comes when the test wants it. */
function later<T>() {
  let answer!: (value: T) => void;
  let refuse!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => ([answer, refuse] = [yes, no]));
  return { promise, answer, refuse };
}

beforeEach(() => {
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.reject(new TypeError('offline'))),
  );
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('a request under way', () => {
  it('keeps its dialog, which tells how it failed', async () => {
    const user = userEvent.setup();
    const created = later<never>();
    vi.spyOn(api, 'createLibrary').mockReturnValue(created.promise);
    const onClose = vi.fn();
    render(NewLibraryDialog, { onClose, onCreated: vi.fn() });
    await user.keyboard('Essays{Enter}{Escape}');
    await user.click(document.querySelector('.backdrop')!);
    expect(button(fr.close).disabled).toBe(true);
    expect(button(fr.cancel).disabled).toBe(true);
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: fr.unsaved })).toBeNull();
    created.refuse(down);
    await screen.findByRole('alert');
    await user.click(button(fr.cancel));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('does not keep it for ever', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    const onClose = vi.fn();
    render(Modal, { title: 'A', onClose, busy: true, children: html('<p>Saving</p>') });
    await user.keyboard('{Escape}');
    expect(onClose).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(30_000);
    expect(screen.getByRole('alert').textContent).toBe(fr.dialog_late);
    await user.keyboard('{Escape}');
    expect(onClose).toHaveBeenCalledOnce();
  });
});

it('a late answer about an account leaves the dialog of another open', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const account = (id: string) => ({
    id,
    email: `${id}@example.org`,
    name: null,
    is_global_admin: false,
    active: true,
  });
  const users = [account('a'), account('b')];
  const list = vi.spyOn(api, 'adminUsers').mockResolvedValue({ users });
  const changed = later<never>();
  vi.spyOn(api, 'changeAccount').mockReturnValue(changed.promise);
  render(AccountList, { user: { id: 'me' } as never });
  await user.click(await screen.findByRole('button', { name: /a@example/ }));
  await user.click(button(fr.save));
  await vi.advanceTimersByTimeAsync(30_000);
  await user.keyboard('{Escape}');
  await user.click(button(/b@example/));
  changed.answer(undefined as never);
  await waitFor(() => expect(list).toHaveBeenCalledTimes(2));
  expect(screen.getByLabelText<HTMLInputElement>(fr.account_email).value).toBe('b@example.org');
});

describe('a dialog that follows a work', () => {
  const state = {
    enabled: true,
    ai: null,
    waiting: 3,
    comics_in_a_day: null,
    sources: [],
    periodical_sources: [],
    runs: [],
  };
  const props = {
    libraryId: 'l',
    filters: [],
    chosen: null,
    total: 1,
    onChanged: vi.fn(),
    onClose: vi.fn(),
  };

  it('forgets a failed refresh with the next one, but not a failed action', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    const load = vi.spyOn(api, 'completion').mockResolvedValue(state);
    render(CompletionDialog, props);
    await screen.findByText(/3/, { selector: '[role=status]' });
    load.mockRejectedValueOnce(down);
    await vi.advanceTimersByTimeAsync(3000);
    await screen.findByRole('alert');
    await vi.advanceTimersByTimeAsync(3000);
    expect(screen.queryByRole('alert')).toBeNull();
    vi.spyOn(api, 'stopCompletion').mockRejectedValue(down);
    await user.click(button(fr.completion_stop));
    await screen.findByRole('alert');
    await vi.advanceTimersByTimeAsync(7000);
    expect(screen.queryByRole('alert')).not.toBeNull();
  }, 15_000);

  it('gives the reasons of the index in the language of the person', async () => {
    const all = { done: 1, total: 1 };
    const failure = { id: 'a', title: 'Emma', format: 'PDF' };
    vi.spyOn(api, 'indexState').mockResolvedValue({
      model: 'm',
      passages: true,
      error: 'embeddings server unreachable',
      books: all,
      texts: all,
      vectors: all,
      copies: { files: 0, size: 0 },
      failure_count: 2,
      failures: [
        { ...failure, reason: 'text' },
        { ...failure, id: 'b', reason: 'meaning' },
      ],
    });
    render(IndexDialog, { libraryId: 'l', onClose: vi.fn() });
    await screen.findByText(fr.index_failed_text.replace(/\s/g, ' '));
    expect(screen.queryByText(fr.index_failed_meaning)).not.toBeNull();
    expect(screen.queryByText(fr.index_stopped.replace(/\s/g, ' '))).not.toBeNull();
    expect(screen.queryByText(/unreachable/)).toBeNull();
  });
});

it('a name that is not known is not left out of a merge without a word', async () => {
  const user = userEvent.setup();
  const none = { total: 0, groups: [] };
  const found = { authors: none, series: none, publishers: none, tags: none };
  vi.spyOn(api, 'duplicates').mockResolvedValue(found as never);
  const suggest = vi.spyOn(api, 'suggestions').mockResolvedValue({ values: ['J. Austen'] });
  const merge = vi.spyOn(api, 'mergeNames').mockResolvedValue({ books: 1 } as never);
  render(NamesDialog, { libraryId: 'l', onChanged: vi.fn(), onClose: vi.fn() });
  const names = await screen.findByLabelText(fr.names_replace);
  await user.type(names, 'J. Austen{Enter}');
  await screen.findByRole('button', { name: `${fr.remove} J. Austen` });
  suggest.mockResolvedValue({ values: [] });
  await user.type(names, 'Nobody');
  await user.type(screen.getByLabelText(fr.names_with), 'Jane Austen{Enter}');
  expect((await screen.findByRole('alert')).textContent).toBe(fr.names_unknown);
  expect(merge).not.toHaveBeenCalled();
  await user.clear(names);
  await user.click(button(fr.names_merge));
  await waitFor(() => expect(merge).toHaveBeenCalledOnce());
  expect(merge.mock.calls[0]!.slice(2)).toEqual([['J. Austen'], 'Jane Austen']);
});

const record = (more: object): BookRecord =>
  ({
    id: 'a',
    library_id: 'l',
    type: 'book',
    title: 'Emma',
    authors: [],
    roles: {},
    issue: {},
    series: null,
    series_index: 1,
    tags: [],
    languages: [],
    identifiers: [],
    custom: [],
    custom_columns: [],
    sources: [],
    completion: { origins: {}, doubts: [] },
    ...more,
  }) as unknown as BookRecord;

describe('the form of a document', () => {
  const props = () => ({ onClose: vi.fn(), onSaved: vi.fn(), onEdited: vi.fn() });
  const issue = {
    publication: 'Le Temps',
    frequency: 'daily',
    issn: '1111-1111',
    title_built: true,
  };
  const paper = record({ type: 'newspaper', series: 'Le Temps', issue });
  const known = [
    { name: 'Le Temps', frequency: 'daily', issn: '1111-1111', issues: 1 },
    { name: 'Le Soir', frequency: 'weekly', issn: '2222-2222', issues: 1 },
  ] as const;
  beforeEach(() => {
    vi.spyOn(api, 'suggestions').mockResolvedValue({ values: [] });
    vi.stubGlobal('URL', { createObjectURL: () => 'blob:', revokeObjectURL: () => {} });
  });
  const field = (label: string) => screen.getByLabelText<HTMLInputElement>(label);

  it('only sends the frequency and the ISSN of an issue that the person wrote', async () => {
    const user = userEvent.setup();
    const publications = later<never>();
    vi.spyOn(api, 'publications').mockReturnValue(publications.promise);
    const edit = vi.spyOn(api, 'editBook').mockResolvedValue(undefined);
    render(EditBookDialog, { ...props(), book: paper });
    const name = field(fr.series__newspaper);
    await user.clear(name);
    await user.type(name, 'Le Soir');
    expect(field(fr.issn_optional).value).toBe('');
    await user.click(button(fr.save));
    await waitFor(() => expect(edit).toHaveBeenLastCalledWith('a', { series: 'Le Soir' }));
    // What is known comes late.
    publications.answer({ publications: known } as never);
    await waitFor(() => expect(field(fr.issn_optional).value).toBe('2222-2222'));
    expect(field(fr.frequency).value).toBe('weekly');
    await user.clear(field(fr.issn_optional));
    await user.type(field(fr.issn_optional), '3333-3333');
    await user.click(button(fr.save));
    const written = { series: 'Le Soir', issue: { issn: '3333-3333' } };
    await waitFor(() => expect(edit).toHaveBeenLastCalledWith('a', written));
  });

  /** Pictures are drawn when the test wants it. */
  function pictures() {
    const drawn: ReturnType<typeof later<object>>[] = [];
    vi.stubGlobal('createImageBitmap', () => {
      const one = later<object>();
      drawn.push(one);
      return one.promise;
    });
    let last = '';
    const context = { fillRect() {}, drawImage: (image: { name: string }) => (last = image.name) };
    vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as never);
    vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation((done) =>
      done(new Blob([last])),
    );
    return {
      drawn,
      draw: (i: number, name: string) => drawn[i]!.answer({ name, width: 1, height: 1 }),
    };
  }

  it('keeps the last of two covers, and shows the texts when it is refused', async () => {
    const user = userEvent.setup();
    const { drawn, draw } = pictures();
    vi.spyOn(api, 'editBook').mockResolvedValue(undefined);
    const replace = vi.spyOn(api, 'replaceCover').mockRejectedValueOnce(down);
    const calls = props();
    render(EditBookDialog, { ...calls, book: record({}) });
    for (const name of ['1.png', '2.png']) {
      await user.upload(field(fr.replace_cover), new File([name], name, { type: 'image/png' }));
    }
    expect(drawn).toHaveLength(2);
    draw(1, 'second');
    await screen.findByRole('radio', { name: fr.new_cover });
    draw(0, 'first');
    await user.type(field(fr.book_title), ' 2');
    await user.click(button(fr.save));
    await waitFor(() => expect(calls.onEdited).toHaveBeenCalledWith('a'));
    expect(replace.mock.calls[0]![1].size).toBe('second'.length);
    expect(screen.queryAllByRole('alert')).not.toEqual([]);
    expect(calls.onSaved).not.toHaveBeenCalled();
  });
});

describe('the date of a book', () => {
  const props = () => ({ onClose: vi.fn(), onSaved: vi.fn(), onEdited: vi.fn() });
  const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name);
  async function saved(change: Partial<BookRecord>, act: (user: UserEvent) => Promise<void>) {
    const user = userEvent.setup();
    const edit = vi.spyOn(api, 'editBook').mockResolvedValue(undefined);
    const calls = props();
    render(EditBookDialog, { ...calls, book: record(change) });
    await act(user);
    await user.click(button(fr.save));
    await waitFor(() => expect(calls.onSaved).toHaveBeenCalled());
    return edit.mock.calls[0]?.[1] ?? null;
  }
  const pick = (user: UserEvent, kind: string) =>
    user.selectOptions(field(fr.date_kind), fr[`date_${kind}` as 'date_day']);

  it('is less than a day, and starts with what is known', async () => {
    const sent = await saved({ pubdate: '1971-03-04' }, async (user) => {
      expect(field(fr.date_day).value).toBe('1971-03-04');
      expect(within(field(fr.date_kind)).queryByText(fr.date_week)).toBeNull();
      await pick(user, 'month');
    });
    expect(sent).toEqual({ pubdate: '1971-03' });
  });

  it('is a whole day when someone says so', async () => {
    const sent = await saved({ pubdate: '1971' }, async (user) => {
      expect(field(fr.year).value).toBe('1971');
      await pick(user, 'day');
      await fireEvent.input(field(fr.date_day), { target: { value: '1971-01-01' } });
    });
    expect(sent).toEqual({ pubdate: '1971-01-01', date_precision: 'day' });
  });

  it('is not lost when a day is asked for and not given', async () => {
    const user = userEvent.setup();
    const edit = vi.spyOn(api, 'editBook').mockResolvedValue(undefined);
    render(EditBookDialog, { ...props(), book: record({ pubdate: '2020-05' }) });
    await pick(user, 'day');
    expect(field(fr.date_day).required).toBe(true);
    await user.click(button(fr.save));
    expect(edit).not.toHaveBeenCalled();
  });

  it('is unknown, even when there was none', async () => {
    const unknown = { pubdate: '' };
    expect(await saved({ pubdate: null }, (user) => pick(user, 'unknown'))).toEqual(unknown);
  });

  it('stays as it was when nobody changes it', async () => {
    const title = (user: UserEvent) => user.type(field(fr.book_title), '!');
    expect(await saved({ pubdate: '1971' }, title)).not.toHaveProperty('pubdate');
  });
});

it('the volumes 1.5 and 15 of a series are two proposals', () => {
  const answer = (series_index: number) => ({
    asking: false,
    answer: { matched: null, cover: null, proposals: { series: 'Dune', series_index } },
  });
  render(ProposalReview, {
    book: record({}),
    sources: [
      { id: 'a', name: 'A' },
      { id: 'b', name: 'B' },
    ],
    states: { a: answer(1.5), b: answer(15) },
    onSaved: vi.fn(),
  });
  const series = screen.getByRole('group', { name: fr.series });
  expect(within(series).queryByLabelText('Dune #1.5')).not.toBeNull();
  expect(within(series).queryByLabelText('Dune #15')).not.toBeNull();
});

it('the date of a source says only what the source knows', async () => {
  const user = userEvent.setup();
  const edit = vi.spyOn(api, 'editBook').mockResolvedValue(undefined);
  render(ProposalReview, {
    book: record({}),
    sources: [{ id: 'a', name: 'A' }],
    states: {
      a: {
        asking: false,
        answer: { matched: null, cover: null, proposals: { pubdate: '1971-03' } },
      },
    },
    onSaved: vi.fn(),
  });
  await user.click(screen.getByLabelText('mars 1971'));
  expect(screen.getByLabelText<HTMLInputElement>(fr.year).value).toBe('1971');
  await user.selectOptions(screen.getByLabelText(fr.date_kind), fr.date_year);
  await user.click(button(`${fr.src_save} (1)`));
  await waitFor(() => expect(edit).toHaveBeenCalled());
  expect(edit.mock.calls[0]![1]).toMatchObject({ pubdate: '1971' });
});

it('a large trash comes in parts', async () => {
  const book = (id: string) => ({ id, title: id, authors: [], deleted_at: '2026-12-30T00:00:00Z' });
  const trash = vi
    .spyOn(api, 'trash')
    .mockResolvedValueOnce({ books: [book('One'), book('Two')], next: 'after Two' } as never)
    // Someone else moved another book there in the meantime.
    .mockResolvedValueOnce({ books: [book('Two'), book('Three')], next: null } as never);
  const user = userEvent.setup();
  render(TrashDialog, { libraryId: 'l', canPurge: false, onClose: vi.fn(), onRestored: vi.fn() });
  await user.click(await screen.findByRole('button', { name: fr.show_more }));
  await screen.findByText('Three');
  expect(trash.mock.calls).toEqual([
    ['l', null],
    ['l', 'after Two'],
  ]);
  expect(screen.getAllByRole('listitem')).toHaveLength(3);
  expect(screen.queryByRole('button', { name: fr.show_more })).toBeNull();
});
