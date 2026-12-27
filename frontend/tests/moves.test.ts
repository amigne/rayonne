import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import MoveBookDialog from '../src/components/MoveBookDialog.svelte';
import Notices from '../src/components/Notices.svelte';
import { api, ApiError } from '../src/lib/api';
import { moves } from '../src/lib/moves.svelte';
import { notices } from '../src/lib/notices.svelte';

const book = { id: 'b', title: 'Emma', library_id: 'here' };
const library = (id: string, role: string) => ({ id, name: `Library ${id}`, role }) as never;

afterEach(() => {
  vi.restoreAllMocks();
  notices.clear();
  moves.cancel();
});

it('offers the other libraries that the user may change', async () => {
  vi.spyOn(api, 'libraries').mockResolvedValue({
    libraries: [library('here', 'admin'), library('read', 'read'), library('there', 'read_write')],
    server_paths: false,
  });
  const move = vi.spyOn(api, 'moveBook').mockResolvedValue({});
  render(MoveBookDialog, { asked: { book } });
  await userEvent.click(await screen.findByRole('button', { name: 'Library there' }));
  expect(screen.queryByRole('button', { name: 'Library here' })).toBeNull();
  expect(screen.queryByRole('button', { name: 'Library read' })).toBeNull();
  expect(move).toHaveBeenCalledWith('b', 'there', false);
});

it('can be undone, without asking again', async () => {
  const move = vi.spyOn(api, 'moveBook').mockResolvedValue({});
  render(Notices);
  const before = moves.done;
  await moves.move(book, library('there', 'admin'));
  expect(moves.done).toBe(before + 1);
  await userEvent.click(await screen.findByRole('button', { name: /^(Undo|Annuler)$/ }));
  expect(move).toHaveBeenLastCalledWith('b', 'here', true);
  await waitFor(() => expect(moves.done).toBe(before + 2));
});

it('asks first when people would lose the book', async () => {
  const refused = new ApiError(400, '', 'move_access_lost', { count: 3 });
  const move = vi.spyOn(api, 'moveBook').mockRejectedValueOnce(refused).mockResolvedValue({});
  await moves.move(book, library('there', 'admin'));
  expect(moves.asked?.lost).toBe(3);
  expect(notices.list).toHaveLength(0);
  render(MoveBookDialog, { asked: moves.asked! });
  expect(screen.getByText('3')).toBeTruthy();
  await userEvent.click(screen.getByRole('button', { name: /anyway|quand même/ }));
  expect(move).toHaveBeenLastCalledWith('b', 'there', true);
  expect(moves.asked).toBeNull();
});

it('points to the same book when it is there already', async () => {
  const refused = new ApiError(400, '', 'move_duplicate', { title: 'Emma', id: 'other' });
  vi.spyOn(api, 'moveBook').mockRejectedValue(refused);
  const onOpen = vi.fn();
  render(Notices, { onOpen });
  await moves.move(book, library('there', 'admin'));
  await userEvent.click(await screen.findByRole('button', { name: /^(Show|Voir)/ }));
  expect(onOpen).toHaveBeenCalledWith('other');
});
