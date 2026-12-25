import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import ImportCalibreDialog from '../src/components/ImportCalibreDialog.svelte';
import { api, ApiError, type ImportAnswer } from '../src/lib/api';

const report = {
  dry_run: true,
  report: { books: 12, new_books: 12, duplicate_books: 0, duplicates: [] },
} as unknown as ImportAnswer;
const done = { dry_run: false, outcome: { imported: 12 } } as unknown as ImportAnswer;

const tab = { opener: window as unknown, location: { href: '' }, close: vi.fn() };
let granted: boolean;
let deleted: boolean;
const imports = vi.fn<(ticket: string, folder: string, commit: boolean) => Promise<ImportAnswer>>();

beforeEach(() => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  granted = false;
  deleted = true;
  tab.location.href = '';
  tab.opener = window;
  tab.close.mockClear();
  vi.spyOn(window, 'open').mockReturnValue(tab as unknown as Window);
  vi.spyOn(api, 'startNextcloud').mockResolvedValue({
    ticket: 't1',
    login: 'https://cloud.example.org/login/v2/flow/abc',
  });
  vi.spyOn(api, 'nextcloudState').mockImplementation(async () => ({ granted }));
  vi.spyOn(api, 'endNextcloud').mockImplementation(async () => ({ deleted }));
  imports.mockReset().mockImplementation(async (_, __, commit) => (commit ? done : report));
  vi.spyOn(api, 'importCalibreNextcloud').mockImplementation((_, from, commit = false) =>
    imports(from.ticket, from.remote_path, commit),
  );
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const button = (name: string) => screen.findByRole('button', { name });
const pause = () => vi.advanceTimersByTimeAsync(2100);

async function open() {
  const onAccessLeft = vi.fn();
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const { unmount } = render(ImportCalibreDialog, {
    libraryId: 'l1',
    serverPaths: false,
    onClose: vi.fn(),
    onImported: vi.fn(),
    onAccessLeft,
  });
  await user.type(screen.getByLabelText(/Adresse de votre Nextcloud/), 'https://cloud.example.org');
  await user.type(screen.getByLabelText(/Dossier de la bibliothèque/), '/Books');
  await user.click(await button('Se connecter à Nextcloud'));
  await button('Renoncer');
  return { user, unmount, onAccessLeft };
}

it('imports from Nextcloud with one agreement, and no password', async () => {
  const { user } = await open();
  expect(document.querySelector('input[type=password]')).toBeNull();
  expect(tab.location.href).toBe('https://cloud.example.org/login/v2/flow/abc');
  expect(tab.opener).toBeNull();
  await pause();
  expect(imports).not.toHaveBeenCalled();

  granted = true;
  await pause();
  await user.click(await button('Confirmer l’import'));
  await screen.findByText('Import terminé.');
  expect(imports.mock.calls).toEqual([
    ['t1', '/Books', false],
    ['t1', '/Books', true],
  ]);
  expect(api.startNextcloud).toHaveBeenCalledTimes(1);
  expect(api.endNextcloud).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole('alert')).toBeNull();
});

it('keeps the access while the folder is corrected', async () => {
  imports.mockRejectedValueOnce(new ApiError(400, '', 'webdav_no_library'));
  const { user } = await open();
  granted = true;
  await pause();
  await screen.findByText(/Aucune bibliothèque Calibre dans ce dossier distant/);
  await user.type(screen.getByLabelText(/Dossier de la bibliothèque/), '2');
  await user.click(await button('Analyser'));
  await button('Confirmer l’import');
  expect(imports).toHaveBeenLastCalledWith('t1', '/Books2', false);
  expect(api.startNextcloud).toHaveBeenCalledTimes(1);
  expect(api.endNextcloud).not.toHaveBeenCalled();
});

it('tells about a refusal, and can start again', async () => {
  await open();
  vi.mocked(api.nextcloudState).mockRejectedValue(new ApiError(400, '', 'nextcloud_refused'));
  await pause();
  await screen.findByText(/Nextcloud n’a pas donné l’accès/);
  await button('Se connecter à Nextcloud');
});

it('gives the access up when this is cancelled or closed', async () => {
  const { user, unmount } = await open();
  await user.click(await button('Renoncer'));
  expect(api.endNextcloud).toHaveBeenCalledTimes(1);
  await user.click(await button('Se connecter à Nextcloud'));
  await button('Renoncer');
  unmount();
  expect(api.endNextcloud).toHaveBeenCalledTimes(2);
  const asked = vi.mocked(api.nextcloudState).mock.calls.length;
  await pause();
  expect(api.nextcloudState).toHaveBeenCalledTimes(asked);
});

it('tells when the access is left in Nextcloud', async () => {
  deleted = false;
  const { user, unmount, onAccessLeft } = await open();
  granted = true;
  await pause();
  await user.click(await button('Confirmer l’import'));
  expect((await screen.findByRole('alert')).textContent).toContain('Appareils et sessions');
  unmount();
  expect(onAccessLeft).not.toHaveBeenCalled();

  granted = false;
  const second = await open();
  second.unmount();
  await waitFor(() => expect(second.onAccessLeft).toHaveBeenCalled());
});
