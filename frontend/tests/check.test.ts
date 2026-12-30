import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import CheckBook from '../src/components/CheckBook.svelte';
import { api, type BookRecord } from '../src/lib/api';

it('only confirms the fields that were on screen', async () => {
  const user = userEvent.setup();
  const doubts = ['title', 'publisher'].map((field) => ({
    field,
    reason: 'disagree',
    choices: [],
  }));
  const book = {
    id: 'b1',
    library_id: 'l1',
    type: 'book',
    title: 'Dune',
    publisher: 'Chilton',
    authors: [],
    completion: { state: 'done', doubts, origins: {} },
  } as unknown as BookRecord;
  const confirm = vi.spyOn(api, 'confirmBook').mockResolvedValue({});
  render(CheckBook, { book, onDone: vi.fn(), onOpen: vi.fn() });
  await user.click(screen.getByRole('button', { name: 'Confirmer' }));
  await waitFor(() => expect(confirm).toHaveBeenCalledWith('b1', ['title', 'publisher'], {}));
});
