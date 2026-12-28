// Files that are given to a book stay its, whatever is opened in the meantime.
import { render, waitFor } from '@testing-library/svelte';
import { expect, it, vi } from 'vitest';
import AddFormats from '../src/components/AddFormats.svelte';
import RatingRow from '../src/components/RatingRow.svelte';
import { api, type BookRecord } from '../src/lib/api';

const book = (id: string) => ({ id, title: id, formats: [] }) as unknown as BookRecord;

it('gives all the files to the book that was open at first', async () => {
  let go = () => {};
  const wait = new Promise<void>((yes) => (go = yes));
  const added = vi.spyOn(api, 'addFormat').mockImplementation(async (_, file) => {
    await wait;
    return { status: 'added', format: file.name } as never;
  });
  const onChanged = vi.fn();
  const { component, rerender } = render(AddFormats, { book: book('a'), onChanged });
  const files = [new File(['x'], 'x.epub'), new File(['x'], 'x.pdf')];
  const done = component.add({ files, folders: [] });
  await waitFor(() => expect(added).toHaveBeenCalledTimes(1));
  await rerender({ book: book('b'), onChanged });
  go();
  await done;
  expect(added.mock.calls.map(([id]) => id)).toEqual(['a', 'a']);
});

it('saves a rating on the book that was open', async () => {
  let go = () => {};
  const wait = new Promise<void>((yes) => (go = yes));
  const saved = vi.spyOn(api, 'setAppreciation').mockImplementation(async () => {
    await wait;
    return {} as never;
  });
  const props = { target: { criterion: 'overall' } as never, label: 'Overall', onSaved: () => {} };
  const { rerender, getByRole } = render(RatingRow, { props: { ...props, bookId: 'a' } });
  getByRole('button', { name: '2 / 5' }).click();
  getByRole('button', { name: '4 / 5' }).click();
  await waitFor(() => expect(saved).toHaveBeenCalledTimes(1));
  await rerender({ ...props, bookId: 'b' });
  go();
  await waitFor(() => expect(saved).toHaveBeenCalledTimes(2));
  expect(saved.mock.calls.map(([id]) => id)).toEqual(['a', 'a']);
});
