import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import ProposalReview from '../src/components/ProposalReview.svelte';
import { firstAsked } from '../src/components/SourceChoice.svelte';
import SourceNames from '../src/components/SourceNames.svelte';
import SourceSettings from '../src/components/SourceSettings.svelte';
import { api, type Answer, type BookRecord } from '../src/lib/api';

it('asks the library of the language of the book first', () => {
  const sources = [
    { id: 'open_library', languages: [] },
    { id: 'bnf', languages: ['fra'] },
    { id: 'dnb', languages: ['deu'] },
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
    grand_comics: true,
    zdb: true,
    wikidata: false,
    grand_comics_token_set: false,
    grand_comics_quota: { most: 30, hours: 1, left: 12 },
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
  expect(screen.getByText(/12.*30/)).toBeTruthy();
  await user.type(
    screen.getByLabelText(/Grand Comics Database.*/, { selector: 'input[type=password]' }),
    'abc',
  );
  await user.click(screen.getByRole('button', { name: 'Enregistrer' }));
  const on = {
    open_library: true,
    bnf: true,
    dnb: true,
    bne: false,
    grand_comics: true,
    zdb: true,
  };
  expect(save).toHaveBeenCalledWith({ ...on, wikidata: false, grand_comics_token: 'abc' });
});

it('names a source with its page and its licence', () => {
  const page = 'https://www.comics.org/issue/1/';
  render(SourceNames, { sources: ['grand_comics', 'bnf'], pages: { grand_comics: page } });
  const link = (name: RegExp) => screen.getByRole<HTMLAnchorElement>('link', { name }).href;
  expect(link(/Grand Comics Database/)).toBe(page);
  expect(link(/CC BY-SA 4.0/)).toBe('https://creativecommons.org/licenses/by-sa/4.0/');
  expect(screen.getAllByRole('link')).toHaveLength(2);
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
  // The server names where they come from.
  const taken = [{ source: 'bnf', url: undefined, fields: ['roles'] }];
  expect(edit).toHaveBeenCalledWith('b', { roles, taken });
});

it('shows tags apart when marks make them other words, and the same one once', () => {
  const book = { id: 'b', library_id: 'l', type: 'book', authors: [], tags: [], languages: [] };
  const tags = ['バス', 'パス', 'Été', 'ete'];
  const answer = { matched: null, cover: null, proposals: { tags } };
  render(ProposalReview, {
    book: { ...book, identifiers: [] } as unknown as BookRecord,
    sources: [{ id: 'bnf', name: 'BnF' }],
    states: { bnf: { asking: false, answer: answer as unknown as Answer } },
    onSaved: vi.fn(),
  });
  for (const tag of ['バス', 'パス', 'Été']) expect(screen.getByText(tag)).toBeTruthy();
  expect(screen.queryByText('ete')).toBeNull();
});
