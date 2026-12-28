// Files that are given to a book stay its, whatever is opened in the meantime.
import { render, waitFor } from '@testing-library/svelte';
import { expect, it, vi } from 'vitest';
import AddFormats from '../src/components/AddFormats.svelte';
import RatingRow from '../src/components/RatingRow.svelte';
import { api, ApiError, type BookRecord } from '../src/lib/api';
import { notices } from '../src/lib/notices.svelte';
import { Upload } from '../src/lib/upload.svelte';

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

it('tells about a file that nobody can answer for any more', async () => {
  let refuse!: (why: unknown) => void;
  const answer = new Promise<never>((_, no) => (refuse = no));
  vi.spyOn(api, 'addFormat').mockReturnValue(answer);
  notices.clear();
  const { component, unmount } = render(AddFormats, { book: book('a'), onChanged: () => {} });
  const done = component.add({ files: [new File(['x'], 'x.epub')], folders: [] });
  unmount();
  refuse(new ApiError(409, 'format_exists', 'Exists'));
  await done;
  expect(notices.list).toHaveLength(1);
  expect(notices.list[0].text).toContain('x.epub');
});

it('keeps the text of a rating that could not be saved', async () => {
  let refuse!: (why: unknown) => void;
  vi.spyOn(api, 'setAppreciation').mockReturnValue(new Promise((_, no) => (refuse = no)));
  notices.clear();
  const props = {
    bookId: 'a',
    target: { criterion: 'overall' } as never,
    label: 'Overall',
    initial: { rating: 3, review: 'A long review', shared: false },
    onSaved: () => {},
  };
  const { unmount, getByRole } = render(RatingRow, { props });
  getByRole('button', { name: '2 / 5' }).click();
  await Promise.resolve();
  unmount();
  refuse(new ApiError(502, 'bad_gateway', 'Down'));
  await waitFor(() => expect(notices.list).toHaveLength(1));
  expect(notices.list[0].text).toContain('A long review');
});

it('sends files that are given during an upload after the others', async () => {
  let go = () => {};
  const wait = new Promise<void>((yes) => (go = yes));
  const sent = vi.spyOn(api, 'uploadBook').mockImplementation(async (_, { name }) => {
    await wait;
    return { status: 'added', title: name } as never;
  });
  const upload = new Upload();
  const first = upload.send('l', { files: [new File(['x'], 'a.epub')], folders: [] });
  const second = upload.send('l', { files: [new File(['x'], 'b.epub')], folders: [] });
  await waitFor(() => expect(sent).toHaveBeenCalledTimes(1));
  expect(upload.items.map((item) => item.state)).toEqual(['uploading', 'waiting']);
  go();
  expect(await Promise.all([first, second])).toEqual([true, true]);
  expect(sent).toHaveBeenCalledTimes(2);
});
