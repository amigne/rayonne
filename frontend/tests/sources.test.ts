import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import ProposalReview from '../src/components/ProposalReview.svelte';
import { firstAsked } from '../src/components/SourceChoice.svelte';
import SourceSettings from '../src/components/SourceSettings.svelte';
import { api, type Answer, type BookRecord } from '../src/lib/api';

it('asks the library of the language of the book first', () => {
  const sources = [
    { id: 'open_library', language: null },
    { id: 'bnf', language: 'fra' },
    { id: 'dnb', language: 'deu' },
  ];
  expect(firstAsked(sources, ['fra'])).toEqual(['open_library', 'bnf']);
  expect(firstAsked(sources, [])).toEqual(['open_library', 'bnf', 'dnb']);
  expect(firstAsked(sources.slice(1), ['eng'])).toEqual(['bnf', 'dnb']);
});

it('turns each free source on or off', async () => {
  const user = userEvent.setup();
  const settings = {
    open_library: true,
    bnf: true,
    dnb: false,
    bne: true,
    google_books: false,
    google_books_key_set: false,
  };
  vi.spyOn(api, 'adminGetSources').mockResolvedValue(settings);
  const save = vi.spyOn(api, 'adminSetSources').mockResolvedValue(settings);
  render(SourceSettings);
  const box = (name: string) => screen.getByRole<HTMLInputElement>('checkbox', { name });
  await waitFor(() => expect(box('Deutsche Nationalbibliothek').checked).toBe(false));
  await user.click(box('Deutsche Nationalbibliothek'));
  await user.click(box('Biblioteca Nacional de España'));
  await user.click(screen.getByRole('button', { name: 'Enregistrer' }));
  expect(save).toHaveBeenCalledWith({ open_library: true, bnf: true, dnb: true, bne: false });
});

it('saves the roles that a library gives', async () => {
  const user = userEvent.setup();
  const edit = vi.spyOn(api, 'editBook').mockResolvedValue(undefined as never);
  const book = { id: 'b', library_id: 'l', type: 'comic', authors: [], tags: [], languages: [] };
  const roles = { artist: ['Albert Uderzo'], writer: ['René Goscinny'] };
  const answer = { matched: null, cover: null, proposals: { roles } };
  render(ProposalReview, {
    book: { ...book, identifiers: [] } as unknown as BookRecord,
    sources: [{ id: 'bnf', name: 'BnF' }],
    states: { bnf: { asking: false, answer: answer as unknown as Answer } },
    onSaved: vi.fn(),
  });
  const name = 'René Goscinny (Scénario) – Albert Uderzo (Dessin)';
  await user.click(screen.getByRole('radio', { name }));
  await user.click(screen.getByRole('button', { name: /\(1\)$/ }));
  expect(edit).toHaveBeenCalledWith('b', { roles });
});
