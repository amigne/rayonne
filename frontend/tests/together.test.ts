import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import EditBooksDialog from '../src/components/EditBooksDialog.svelte';
import Notices from '../src/components/Notices.svelte';
import { api, type SharedValues } from '../src/lib/api';
import { messages } from '../src/lib/i18n';
import { moves } from '../src/lib/moves.svelte';
import { notices } from '../src/lib/notices.svelte';
import { changeOf, entry, isComplete } from '../src/lib/together';

const fr = messages.fr;
const shared: SharedValues = {
  total: 3,
  names: {
    tags: [
      { name: 'SF', books: 3 },
      { name: 'Old', books: 1 },
    ],
  },
  values: {
    type: { value: 'book' },
    series: { several: true },
    publisher: { value: 'House' },
    '#shelf': { value: null },
  },
  columns: [
    { label: 'shelf', name: 'Shelf', datatype: 'text', is_multiple: false, choices: null },
    { label: 'sum', name: 'Sum', datatype: 'composite', is_multiple: false, choices: null },
  ],
};
const over = {
  total: 3,
  done: 3,
  over: true,
  changed: 3,
  interrupted: false,
  error: null,
  error_book: null,
};

beforeEach(() => {
  vi.spyOn(api, 'sharedValues').mockResolvedValue(shared);
  vi.spyOn(api, 'suggestions').mockResolvedValue({ values: [] } as never);
});
afterEach(() => {
  vi.restoreAllMocks();
  notices.clear();
});

async function open() {
  const onStarted = vi.fn();
  render(EditBooksDialog, {
    libraryId: 'l',
    chosen: ['a', 'b', 'c'],
    inOrder: () => Promise.resolve(['c', 'b', 'a']),
    onClose: vi.fn(),
    onStarted,
  });
  await screen.findByRole('combobox', { name: fr.tags });
  return { user: userEvent.setup(), onStarted };
}
const mode = (name: string) => screen.getByRole<HTMLSelectElement>('combobox', { name });
const press = (name: string | RegExp) => userEvent.click(screen.getByRole('button', { name }));

it('shows what the books share, and changes nothing by itself', async () => {
  const { user } = await open();
  const now = (name: string) =>
    document.getElementById(mode(name).getAttribute('aria-describedby')!)!.textContent;
  expect(now(fr.tags)).toBe(`SF + ${fr.edit_several}`);
  expect(now(fr.series)).toBe(fr.edit_several);
  expect(now(fr.publisher)).toBe('House');
  expect(now('Shelf')).toBe(fr.edit_none);
  // What Calibre computes, and people of comics, are not there.
  expect(screen.queryByText('Sum')).toBeNull();
  expect(screen.queryByText(fr.role_writer)).toBeNull();
  await press(fr.edit_review);
  expect(screen.getByRole('alert').textContent).toBe(fr.rejected_nothing_to_change);
  // A value that is missing erases nothing.
  await user.selectOptions(mode(fr.tags), 'replace');
  await press(fr.edit_review);
  expect(screen.getByRole('alert').textContent).toContain(fr.rejected_value_needed);
});

it('asks for the change once it was reviewed, in the order shown for numbers', async () => {
  const start = vi.spyOn(api, 'editTogether').mockResolvedValue({ id: 'e', total: 3 });
  vi.spyOn(api, 'edited').mockResolvedValue(over);
  const undo = vi.spyOn(api, 'undoTogether').mockResolvedValue({ id: 'e', total: 3 });
  render(Notices);
  const { user, onStarted } = await open();
  await user.selectOptions(mode(fr.tags), 'change');
  await user.type(screen.getByLabelText(fr.edit_add), 'New');
  await user.click(screen.getByRole('checkbox', { name: /Old/ }));
  await user.selectOptions(mode(fr.series), 'set');
  await user.type(
    // The library compares with plain spaces.
    screen.getByLabelText(fr.edit_new_of.replace('{name}', fr.series).replace('\u00a0', ' ')),
    'Saga',
  );
  await user.click(screen.getByRole('checkbox', { name: fr.edit_numbers }));
  await user.selectOptions(mode(fr.publisher), 'empty');
  await press(fr.edit_review);
  const dialog = within(screen.getByRole('dialog'));
  expect(dialog.getByText('ajouter New ; retirer Old')).toBeTruthy();
  expect(dialog.getByText('Saga')).toBeTruthy();
  expect(start).not.toHaveBeenCalled();
  const before = moves.done;
  await press(/^Modifier 3/);
  expect(start).toHaveBeenCalledWith('l', ['c', 'b', 'a'], {
    tags: { add: ['New'], remove: ['Old'] },
    series: 'Saga',
    number_from: 1,
    empty: ['publisher'],
  });
  await waitFor(() => expect(onStarted).toHaveBeenCalled());
  await waitFor(() => expect(moves.done).toBe(before + 1));
  await press(fr.undo);
  expect(undo).toHaveBeenCalledWith('e');
});

it('gives all the books what is known of their date, or that nobody knows it', async () => {
  const start = vi.spyOn(api, 'editTogether').mockResolvedValue({ id: 'e', total: 3 });
  vi.spyOn(api, 'edited').mockResolvedValue(over);
  const { user } = await open();
  await user.selectOptions(mode(fr.published), 'set');
  await user.selectOptions(mode(fr.date_kind), 'year');
  expect(within(mode(fr.date_kind)).queryByText(fr.date_unknown)).toBeNull();
  await user.type(screen.getByRole('spinbutton', { name: fr.year }), '1971');
  await press(fr.edit_review);
  expect(within(screen.getByRole('dialog')).getByText('1971')).toBeTruthy();
  await press(fr.back);
  await user.selectOptions(mode(fr.published), fr.date_unknown);
  await press(fr.edit_review);
  expect(within(screen.getByRole('dialog')).getByText(fr.date_unknown)).toBeTruthy();
  await press(/^Modifier 3/);
  expect(start).toHaveBeenCalledWith('l', ['a', 'b', 'c'], { empty: ['pubdate'] });
});

it('says which book prevented the change', async () => {
  vi.spyOn(api, 'editTogether').mockResolvedValue({ id: 'e', total: 3 });
  const error = { error: '', code: 'date_invalid' };
  vi.spyOn(api, 'edited').mockResolvedValue({ ...over, changed: 0, error, error_book: 'Emma' });
  render(Notices);
  const { user } = await open();
  await user.selectOptions(mode(fr.publisher), 'empty');
  await press(fr.edit_review);
  await press(/^Modifier 3/);
  const alert = await screen.findByText(/Emma/);
  expect(alert.textContent).toContain(fr.edit_failed);
  expect(screen.queryByRole('button', { name: fr.undo })).toBeNull();
});

it('writes each property where the server expects it', () => {
  const one = (over: object) => ({ ...entry(), ...over });
  const entries = {
    type: one({ mode: 'set', value: 'comic' }),
    writer: one({ mode: 'replace', replace: ['Ann'] }),
    artist: one({ mode: 'empty' }),
    '#shelf': one({ mode: 'set', value: 'B2' }),
    '#moods': one({ mode: 'change', remove: ['sad'] }),
    '#gone': one({ mode: 'empty' }),
    tags: entry(),
  };
  expect(changeOf(entries as never, null)).toEqual({
    type: 'comic',
    roles: { writer: { replace: ['Ann'] } },
    custom: { shelf: { replace: ['B2'] }, moods: { remove: ['sad'] } },
    empty: ['artist', '#gone'],
  });
  expect(isComplete(one({ mode: 'set', value: ' ' }) as never)).toBe(false);
  expect(isComplete(one({ mode: 'change' }) as never)).toBe(false);
  expect(isComplete(one({ mode: 'empty' }) as never)).toBe(true);
});
