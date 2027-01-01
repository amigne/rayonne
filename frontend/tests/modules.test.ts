import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import ModuleSettings from '../src/components/ModuleSettings.svelte';
import SourceNames from '../src/components/SourceNames.svelte';
import { api, ApiError, type ModuleDescription, type ModuleSetup } from '../src/lib/api';

const description: ModuleDescription = {
  id: 'example',
  name: 'Example catalogue',
  types: ['book'],
  languages: ['fra'],
  fields: ['title', 'summary'],
  may_be_kept: true,
  seconds_between_requests: 1,
  attribution: null,
};
const setup = (more: Partial<ModuleSetup> = {}): ModuleSetup => ({
  id: 'm',
  url: 'http://module:8090',
  key_set: true,
  enabled: true,
  completes: false,
  description,
  ...more,
});

it('tries a module, then adds it', async () => {
  const user = userEvent.setup();
  vi.spyOn(api, 'adminGetModules').mockResolvedValue({ modules: [] });
  const test = vi.spyOn(api, 'adminTestModule').mockResolvedValue(description);
  const add = vi.spyOn(api, 'adminAddModule').mockResolvedValue({ modules: [setup()] });
  const names = vi.spyOn(api, 'sourceModules').mockResolvedValue({ modules: [] });
  render(ModuleSettings);
  await user.click(await screen.findByRole('button', { name: 'Ajouter un module' }));
  await user.type(screen.getByLabelText('Adresse du module'), 'http://module:8090');
  await user.type(screen.getByLabelText(/^Clé/), 'secret');
  await user.click(screen.getByRole('button', { name: 'Essayer' }));
  expect(await screen.findByText('Example catalogue')).toBeTruthy();
  expect(test).toHaveBeenCalledWith({ url: 'http://module:8090', key: 'secret', id: undefined });
  await user.click(screen.getByLabelText(/^Compléter aussi/));
  await user.click(screen.getByRole('button', { name: 'Enregistrer' }));
  await waitFor(() => expect(names).toHaveBeenCalled());
  expect(add).toHaveBeenCalledWith({
    url: 'http://module:8090',
    key: 'secret',
    enabled: true,
    completes: true,
  });
  expect(screen.getByText('http://module:8090')).toBeTruthy();
});

it('tells why a module does not work, and lets it take no part if it must not be kept', async () => {
  const user = userEvent.setup();
  vi.spyOn(api, 'adminGetModules').mockResolvedValue({ modules: [] });
  const wrong = new ApiError(400, 'English', 'module_wrong', { field: 'fields' });
  const test = vi.spyOn(api, 'adminTestModule').mockRejectedValueOnce(wrong);
  render(ModuleSettings);
  await user.click(await screen.findByRole('button', { name: 'Ajouter un module' }));
  await user.type(screen.getByLabelText('Adresse du module'), 'http://module:8090');
  await user.click(screen.getByRole('button', { name: 'Essayer' }));
  expect((await screen.findByRole('alert')).textContent).toContain('fields');
  test.mockResolvedValue({ ...description, may_be_kept: false });
  await user.click(screen.getByRole('button', { name: 'Essayer' }));
  await screen.findByText('Example catalogue');
  expect(screen.getByLabelText<HTMLInputElement>(/^Compléter aussi/).disabled).toBe(true);
});

it('turns a module off without asking it, and removes it once sure', async () => {
  const user = userEvent.setup();
  vi.spyOn(api, 'adminGetModules').mockResolvedValue({ modules: [setup()] });
  vi.spyOn(api, 'sourceModules').mockResolvedValue({ modules: [] });
  const off = { modules: [setup({ enabled: false })] };
  const change = vi.spyOn(api, 'adminChangeModule').mockResolvedValue(off);
  const remove = vi.spyOn(api, 'adminRemoveModule').mockResolvedValue({ modules: [] });
  render(ModuleSettings);
  await user.click(await screen.findByRole('button', { name: 'Modifier Example catalogue' }));
  await user.click(screen.getByLabelText('Interroger ce module'));
  await user.click(screen.getByRole('button', { name: 'Enregistrer' }));
  expect(await screen.findByText(/désactivé/)).toBeTruthy();
  expect(change).toHaveBeenCalledWith('m', { enabled: false, completes: false });

  await user.click(screen.getByRole('button', { name: /^Supprimer le module Example/ }));
  expect(remove).not.toHaveBeenCalled();
  const sure = screen.getByRole('group', { name: 'Supprimer le module' });
  await user.click(within(sure).getByRole('button', { name: 'Supprimer le module' }));
  expect(await screen.findByText('Aucun module.')).toBeTruthy();
});

it('names a module and what it asks to show', async () => {
  const attribution = { text: 'Data of the example', url: 'https://example.org/licence' };
  const known = { id: 'module-1', name: 'Example catalogue', attribution };
  vi.spyOn(api, 'sourceModules').mockResolvedValue({ modules: [known] });
  render(SourceNames, { sources: ['module-1'], pages: {} });
  expect(await screen.findByText(/Example catalogue/)).toBeTruthy();
  const link = screen.getByRole<HTMLAnchorElement>('link', { name: 'Data of the example' });
  expect(link.href).toBe('https://example.org/licence');
});
