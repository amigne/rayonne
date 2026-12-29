import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import Notices from '../src/components/Notices.svelte';
import { api, ApiError } from '../src/lib/api';
import { dragEnded, dragStarted, dropped, hasFiles, ignoreDrop } from '../src/lib/drop';
import { notices } from '../src/lib/notices.svelte';
import { Upload } from '../src/lib/upload.svelte';

const file = (name: string) => new File(['content'], name);

/** A drag, as the browser describes it. */
function drag(types: string[], items: { file?: File; folder?: string }[] = []): DragEvent {
  const event = new Event('drop', { bubbles: true, cancelable: true });
  const data = {
    types,
    dropEffect: 'copy',
    items: items.map(({ file, folder }) => ({
      kind: 'file',
      getAsFile: () => file ?? new File([], folder!),
      webkitGetAsEntry: () => ({ isDirectory: !!folder, name: folder ?? file!.name }),
    })),
  };
  return Object.assign(event, { dataTransfer: data }) as unknown as DragEvent;
}

describe('a drag', () => {
  afterEach(dragEnded);

  it('is about files only when they come from outside', () => {
    expect(hasFiles(drag(['Files']))).toBe(true);
    expect(hasFiles(drag(['text/plain']))).toBe(false);
    // A cover of this page, or an image of another one.
    dragStarted(new Event('dragstart'));
    expect(hasFiles(drag(['Files']))).toBe(false);
    dragEnded();
    expect(hasFiles(drag(['text/html', 'Files']))).toBe(false);
  });

  it('that the page cancelled does not count', () => {
    const start = new Event('dragstart', { cancelable: true });
    start.preventDefault();
    dragStarted(start);
    expect(hasFiles(drag(['Files']))).toBe(true);
  });

  it('beside a target does not open the file', () => {
    const beside = drag(['Files']);
    ignoreDrop(beside);
    expect(beside.defaultPrevented).toBe(true);
    expect(beside.dataTransfer!.dropEffect).toBe('none');
    const text = drag(['text/plain']);
    ignoreDrop(text);
    expect(text.defaultPrevented).toBe(false);
  });

  it('tells files and folders apart', () => {
    const one = file('One.epub');
    const { files, folders } = dropped(
      drag(['Files'], [{ file: one }, { folder: 'Novels' }]).dataTransfer,
    );
    expect(files).toEqual([one]);
    expect(folders).toEqual(['Novels']);
  });
});

describe('an upload', () => {
  afterEach(() => vi.restoreAllMocks());

  it('goes on after a file that is refused', async () => {
    const answers: Record<string, string> = { 'B.pdf': 'duplicate', 'C.CBZ': 'restored' };
    const sent = vi.spyOn(api, 'uploadBook').mockImplementation(async (_, { name }) => {
      if (name === 'A.epub') throw new ApiError(400, '', 'damaged');
      return { status: answers[name] ?? 'created', book_id: '1', format: 'epub', title: 'Title' };
    });
    const upload = new Upload();
    const files = ['notes.txt', 'A.epub', 'B.pdf', 'C.CBZ', 'D.epub'].map(file);
    expect(await upload.send('l1', { files, folders: ['Novels'] })).toBe(true);
    expect(upload.items.map(({ state }) => state)).toEqual([
      'error',
      'error',
      'duplicate',
      'restored',
      'imported',
      'error',
    ]);
    expect(upload.failed).toBe(3);
    // Neither the text nor the folder left the browser.
    expect(sent.mock.calls.map(([library, { name }]) => `${library} ${name}`)).toEqual([
      'l1 A.epub',
      'l1 B.pdf',
      'l1 C.CBZ',
      'l1 D.epub',
    ]);
  });

  it('changes nothing with files that are already there', async () => {
    vi.spyOn(api, 'uploadBook').mockResolvedValue({
      status: 'duplicate',
      book_id: '1',
      format: 'epub',
    });
    const upload = new Upload();
    expect(await upload.send('l1', { files: [file('A.epub')], folders: [] })).toBe(false);
  });
});

describe('notices', () => {
  beforeEach(() => vi.useFakeTimers({ shouldAdvanceTime: true }));
  afterEach(() => {
    notices.clear();
    vi.useRealTimers();
  });

  it('go away by themselves, except errors', async () => {
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(Notices);
    notices.add({ text: 'Saved', error: false });
    notices.add({ text: 'Refused', error: true });
    expect((await screen.findByRole('status')).textContent).toContain('Saved');
    expect((await screen.findByRole('alert')).textContent).toContain('Refused');
    await vi.advanceTimersByTimeAsync(60_000);
    expect(screen.queryByText('Saved')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Fermer' }));
    expect(screen.queryByText('Refused')).toBeNull();
  });

  it('stay while someone reads them', async () => {
    const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
    render(Notices);
    notices.add({ text: 'Saved', error: false });
    await user.hover(await screen.findByText('Saved'));
    await vi.advanceTimersByTimeAsync(60_000);
    screen.getByText('Saved');
    await user.unhover(screen.getByText('Saved'));
    await vi.advanceTimersByTimeAsync(10_000);
    expect(screen.queryByText('Saved')).toBeNull();
  });
});
