import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import ImportCalibreDialog from '../src/components/ImportCalibreDialog.svelte';
import { api, ApiError, type ImportAnswer, type ImportView } from '../src/lib/api';

const report = {
  report: { books: 12, new_books: 12, duplicate_books: 0, duplicates: [] },
} as unknown as ImportAnswer;
const started = { import: { state: 'running' } } as unknown as ImportAnswer;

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
  imports.mockReset().mockImplementation(async (_, __, commit) => (commit ? started : report));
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
  const onStarted = vi.fn();
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  const { unmount } = render(ImportCalibreDialog, {
    libraryId: 'l1',
    serverPaths: false,
    onClose: vi.fn(),
    onStarted,
    onAccessLeft,
  });
  await user.type(screen.getByLabelText(/Adresse de votre Nextcloud/), 'https://cloud.example.org');
  await user.type(screen.getByLabelText(/Dossier de la bibliothèque/), '/Books');
  await user.click(await button('Se connecter à Nextcloud'));
  await button('Renoncer');
  return { user, unmount, onAccessLeft, onStarted };
}

it('imports from Nextcloud with one agreement, and no password', async () => {
  const { user, unmount, onStarted } = await open();
  expect(document.querySelector('input[type=password]')).toBeNull();
  expect(tab.location.href).toBe('https://cloud.example.org/login/v2/flow/abc');
  expect(tab.opener).toBeNull();
  await pause();
  expect(imports).not.toHaveBeenCalled();

  granted = true;
  await pause();
  await user.click(await button('Confirmer l’import'));
  await waitFor(() => expect(onStarted).toHaveBeenCalled());
  expect(imports.mock.calls).toEqual([
    ['t1', '/Books', false],
    ['t1', '/Books', true],
  ]);
  expect(api.startNextcloud).toHaveBeenCalledTimes(1);
  // The import has the access now.
  unmount();
  expect(api.endNextcloud).not.toHaveBeenCalled();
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

it('asks to sign in again once the access is over', async () => {
  const { user } = await open();
  granted = true;
  await pause();
  imports.mockRejectedValueOnce(new ApiError(400, '', 'nextcloud_expired'));
  await user.click(await button('Confirmer l’import'));
  await button('Se connecter à Nextcloud');
  expect(screen.queryByRole('button', { name: 'Confirmer l’import' })).toBeNull();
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
  await user.click(await button('Renoncer'));
  expect((await screen.findByRole('alert')).textContent).toContain('Appareils et sessions');
  unmount();
  expect(onAccessLeft).not.toHaveBeenCalled();

  granted = false;
  const second = await open();
  second.unmount();
  await waitFor(() => expect(second.onAccessLeft).toHaveBeenCalled());
});

it('gives a new access to an import that waits for it', async () => {
  const resumes = vi.spyOn(api, 'resumeImport').mockResolvedValue({ import: null });
  const resume = {
    source: 'webdav',
    address: 'https://nas.example.org/dav',
    folder: '/Books',
  } as unknown as ImportView;
  const onStarted = vi.fn();
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  render(ImportCalibreDialog, {
    libraryId: 'l1',
    serverPaths: true,
    resume,
    onClose: vi.fn(),
    onStarted,
    onAccessLeft: vi.fn(),
  });
  expect(screen.queryByRole('tab')).toBeNull();
  const address = screen.getByLabelText<HTMLInputElement>(/URL du serveur WebDAV/);
  expect([address.value, address.disabled]).toEqual(['https://nas.example.org/dav', true]);
  await user.type(screen.getByLabelText(/Nom d’utilisateur/), 'me');
  await user.type(screen.getByLabelText(/^Mot de passe/), 'new');
  await user.click(await button('Continuer l’import'));
  expect(resumes).toHaveBeenCalledWith('l1', { username: 'me', password: 'new' });
  await waitFor(() => expect(onStarted).toHaveBeenCalled());
});

it('signs in again to the Nextcloud of an import', async () => {
  const start = vi
    .spyOn(api, 'startNextcloud')
    .mockResolvedValue({ ticket: 't', login: 'https://cloud.example.org/nc/login' });
  vi.spyOn(window, 'open').mockReturnValue(null);
  const resume = {
    source: 'nextcloud',
    address: 'https://cloud.example.org/nc/remote.php/dav/files/me%201',
    folder: '/Books',
  } as unknown as ImportView;
  const user = userEvent.setup({ advanceTimers: vi.advanceTimersByTime });
  render(ImportCalibreDialog, {
    libraryId: 'l1',
    serverPaths: true,
    resume,
    onClose: vi.fn(),
    onStarted: vi.fn(),
    onAccessLeft: vi.fn(),
  });
  await user.click(await button('Se connecter à Nextcloud'));
  expect(start).toHaveBeenCalledWith('l1', 'https://cloud.example.org/nc');
});

it('shows two books that look the same in the report', async () => {
  const same = 'Dune [isbn:1]';
  const found = { ...report.report, duplicate_books: 2, duplicates: [same, same] };
  imports.mockResolvedValue({ report: found } as unknown as ImportAnswer);
  await open();
  granted = true;
  await pause();
  expect(await screen.findAllByText(same)).toHaveLength(2);
});
