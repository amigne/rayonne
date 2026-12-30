import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import NamesDialog from '../src/components/NamesDialog.svelte';
import { api } from '../src/lib/api';

it('tells which names the library does not have', async () => {
  const user = userEvent.setup();
  const none = { total: 0, groups: [] };
  const all = { authors: none, series: none, publishers: none, tags: none };
  vi.spyOn(api, 'duplicates').mockResolvedValue(all);
  vi.spyOn(api, 'suggestions').mockResolvedValue({ values: ['Verne J.'] });
  vi.spyOn(api, 'mergeNames').mockResolvedValue({ books: 0, unknown: ['Verne J.'] });
  render(NamesDialog, { libraryId: 'l1', onChanged: vi.fn(), onClose: vi.fn() });
  await user.type(await screen.findByLabelText('Noms à remplacer'), 'Verne J.{Enter}');
  await user.type(screen.getByLabelText('Par'), 'Jules Verne');
  await user.click(screen.getByRole('button', { name: 'Fusionner' }));
  expect(await screen.findByText(/Inconnus dans cette bibliothèque : Verne J\.\./)).toBeTruthy();
});
