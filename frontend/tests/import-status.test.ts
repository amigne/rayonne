import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import ImportReminder from '../src/components/ImportReminder.svelte';
import ImportStatus from '../src/components/ImportStatus.svelte';
import { api, type ImportView } from '../src/lib/api';
import { duration, percent, size } from '../src/lib/imports';

const running: ImportView = {
  id: 'i1',
  library_id: 'l1',
  library: 'Romans',
  mine: true,
  source: 'webdav',
  address: 'https://nas.example.org',
  folder: '/Books',
  state: 'running',
  stopping: false,
  only_problems: false,
  problem: null,
  resume_at: null,
  title: 'Dracula',
  books: { done: 30, total: 542 },
  bytes: { done: 7.4e9, total: 21.5e9 },
  left_seconds: 7200,
  outcome: { imported: 30, skipped_duplicates: 0, skipped_trashed: 0 } as ImportView['outcome'],
  problems: 0,
  files: [],
  access: null,
};
let view: ImportView | null;

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  localStorage.clear();
  view = running;
  vi.spyOn(api, 'lastImport').mockImplementation(async () => ({ import: view }));
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const later = () => vi.advanceTimersByTimeAsync(3100);

function open() {
  const onBooks = vi.fn();
  const onAccess = vi.fn();
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const { unmount } = render(ImportStatus, { libraryId: 'l1', onBooks, onAccess });
  return { user, unmount, onBooks, onAccess };
}

it('shows how far an import is, and the books that arrive', async () => {
  const { onBooks } = open();
  await screen.findByText(/30 document\(s\) sur 542/);
  expect(screen.getByRole('progressbar')).toHaveProperty('value', 34);
  expect(screen.getByText(/Encore 2 heures environ/).textContent).toContain('Dracula');
  // Each book is not said aloud.
  const said = screen.getByRole('status').textContent;
  view = { ...running, title: 'Emma', books: { done: 31, total: 542 } };
  await later();
  expect(onBooks).toHaveBeenCalledTimes(1);
  expect(screen.getByRole('status').textContent).toBe(said);
});

it('tells why an import waits, and can try at once', async () => {
  const resumes = vi.spyOn(api, 'resumeImport').mockResolvedValue({ import: running });
  view = { ...running, problem: 'webdav_unreachable', resume_at: '2026-12-27T10:00:00Z' };
  const { user } = open();
  await user.click(await screen.findByRole('button', { name: 'Réessayer maintenant' }));
  expect(resumes).toHaveBeenCalledWith('l1');
  expect(screen.queryByText(/Prochain essai/)).toBeNull();
});

it('asks before it stops an import', async () => {
  const stops = vi
    .spyOn(api, 'stopImport')
    .mockResolvedValue({ import: { ...running, stopping: true } });
  const { user } = open();
  await user.click(await screen.findByRole('button', { name: 'Arrêter l’import' }));
  expect(stops).not.toHaveBeenCalled();
  const sure = screen.getByRole('dialog');
  expect(sure.textContent).toContain('30 document');
  await user.click(sure.querySelector('.actions .primary')!);
  await screen.findByText('Arrêt de l’import…');
});

it('only asks the one who started it for a new access', async () => {
  view = { ...running, state: 'needs_access', problem: 'webdav_refused' };
  const { user, onAccess } = open();
  await user.click(await screen.findByRole('button', { name: 'Donner un nouvel accès' }));
  expect(onAccess).toHaveBeenCalledWith(view);
  view = { ...view, mine: false };
  await later();
  expect(screen.queryByRole('button', { name: 'Donner un nouvel accès' })).toBeNull();
});

it('lists the files that failed, until the result is read', async () => {
  view = {
    ...running,
    state: 'done',
    problems: 2,
    files: [
      { title: 'Emma', format: 'PDF', book_id: 'b1', reason: 'missing' },
      { title: 'Nemo', format: null, book_id: 'b2', reason: 'too_large' },
    ],
    access: 'left',
  };
  const { user, unmount, onAccess } = open();
  await screen.findByText('Emma · PDF — introuvable à la source');
  expect(screen.getByRole('alert').textContent).toContain('Appareils et sessions');
  await user.click(screen.getByRole('button', { name: 'Réessayer ces fichiers' }));
  expect(onAccess).toHaveBeenCalled();
  await user.click(screen.getByRole('button', { name: 'Fermer' }));
  expect(screen.queryByText('Import terminé.', { selector: 'h2' })).toBeNull();
  unmount();
  open();
  await later();
  expect(screen.queryByText('Import terminé.', { selector: 'h2' })).toBeNull();
});

it('reminds of an import elsewhere than in its library', async () => {
  vi.spyOn(api, 'imports').mockImplementation(async () => ({ imports: [running] }));
  const onShow = vi.fn();
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const { rerender } = render(ImportReminder, { except: '', onShow });
  await user.click(await screen.findByRole('button', { name: /«\sRomans\s»\s: 34\s%/ }));
  expect(onShow).toHaveBeenCalledWith('l1');
  await rerender({ except: 'l1' });
  expect(screen.queryByRole('button')).toBeNull();
});

it('writes sizes and times with their unit', () => {
  expect(size(21.46e9, 'en')).toBe('21.5 GB');
  expect(size(3_400_000, 'en')).toBe('3.4 MB');
  expect(duration(20, 'en')).toBe('1 minute');
  expect(duration(9000, 'en')).toBe('3 hours');
  expect(duration(4 * 86_400, 'en')).toBe('4 days');
  expect(percent({ ...running, bytes: { done: 0, total: 0 } })).toBe(5);
  expect(percent({ ...running, bytes: { done: 0, total: null } })).toBe(5);
});

it('does not offer to try again files of documents that are not here', async () => {
  const file = { title: 'Emma', format: 'PDF', book_id: null, reason: 'missing' };
  view = { ...running, state: 'done', problems: 1, files: [file] };
  open();
  await screen.findByText('Emma · PDF — introuvable à la source');
  expect(screen.queryByRole('button', { name: 'Réessayer ces fichiers' })).toBeNull();
});

it('does not tell in a library what failed in another one', async () => {
  let refuse!: (reason: unknown) => void;
  const answer = new Promise<never>((_, no) => (refuse = no));
  vi.spyOn(api, 'resumeImport').mockReturnValue(answer);
  view = { ...running, problem: 'webdav_unreachable' };
  const props = { onBooks: vi.fn(), onAccess: vi.fn() };
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const { rerender } = render(ImportStatus, { ...props, libraryId: 'l1' });
  await user.click(await screen.findByRole('button', { name: 'Réessayer maintenant' }));
  await rerender({ ...props, libraryId: 'l2' });
  await screen.findByRole('button', { name: 'Réessayer maintenant' });
  refuse(new TypeError('Failed to fetch'));
  await later();
  expect(screen.queryByRole('alert')).toBeNull();
});

it('does not ask again before the last answer came', async () => {
  const asks = vi.spyOn(api, 'imports').mockReturnValue(new Promise(() => {}));
  render(ImportReminder, { except: '', onShow: vi.fn() });
  await vi.advanceTimersByTimeAsync(29_000);
  expect(asks).toHaveBeenCalledTimes(1);
});
