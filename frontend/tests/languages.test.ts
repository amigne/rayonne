import { cleanup, render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { get } from 'svelte/store';
import { afterEach, beforeAll, expect, it, vi } from 'vitest';
import LanguagesInput from '../src/components/LanguagesInput.svelte';
import ProposalReview from '../src/components/ProposalReview.svelte';
import { api, type Answer, type BookRecord } from '../src/lib/api';
import { locale } from '../src/lib/i18n';
import {
  findLanguage,
  isLanguage,
  languageName,
  loadLanguages,
  suggestLanguages,
} from '../src/lib/languages';

const LANGUAGES = [
  { code: 'eng', en: 'English', fr: 'anglais', also: ['en'] },
  { code: 'fra', en: 'French', fr: 'français', also: ['fr', 'fre'] },
  { code: 'frm', en: 'Middle French', fr: 'moyen français' },
  { code: 'fry', en: 'Western Frisian', fr: 'frison occidental', also: ['fy'] },
  { code: 'aaa', en: 'Ghotuo', fr: 'ghotuo' },
];

beforeAll(async () => {
  vi.spyOn(api, 'languages').mockResolvedValue({ languages: LANGUAGES });
  vi.spyOn(api, 'suggestions').mockResolvedValue({ values: ['frm', 'eng'] });
  // The browser has no name for this one.
  expect(get(languageName)('fra')).toBe('français');
  expect(api.languages).not.toHaveBeenCalled();
  expect(get(isLanguage)('elvish')).toBe(true);
  get(languageName)('aaa');
  await waitFor(() => expect(get(languageName)('aaa')).toBe('ghotuo'));
  await loadLanguages();
  expect(api.languages).toHaveBeenCalledTimes(1);
});
afterEach(() => {
  cleanup();
  locale.set('fr');
});

it('finds a language in every way of writing it', () => {
  for (const text of ['français', 'Francais', 'French', 'fr', 'fre', 'FRA']) {
    expect(get(findLanguage)(text)?.code, text).toBe('fra');
  }
  for (const text of ['', 'qwertzuiop', 'franc']) expect(get(findLanguage)(text)).toBeUndefined();
  expect(get(isLanguage)('elvish')).toBe(false);
  expect(get(languageName)('elvish')).toBe('elvish');
});

it('suggests the languages in use first', () => {
  const codes = (text: string) => get(suggestLanguages)(text, ['frm', 'eng']).map((l) => l.code);
  expect(codes('')).toEqual(['frm', 'eng']);
  expect(codes('fran')).toEqual(['frm', 'fra']);
  expect(codes('fr')).toEqual(['frm', 'fra', 'fry']);
  expect(codes('qwertz')).toEqual([]);
});

async function open(values: string[]) {
  const user = userEvent.setup();
  const { component } = render(LanguagesInput, { library: 'l', label: 'Langues', values });
  const input = screen.getByLabelText('Langues');
  const shown = () => screen.queryAllByRole('listitem').map((li) => li.firstChild!.textContent);
  return { user, input, shown, component };
}

it('adds languages by name, once and in order', async () => {
  const { user, input, shown } = await open(['eng']);
  await user.type(input, 'fre{Enter}');
  await user.type(input, 'French{Enter}');
  await user.type(input, 'English');
  await user.tab();
  expect(shown().map((name) => name!.trim())).toEqual(['anglais', 'français']);
  expect(screen.queryByRole('alert')).toBeNull();
  locale.set('en');
  await waitFor(() => expect(shown()[1]!.trim()).toBe('French'));
});

it('refuses what is not a language, and says so', async () => {
  const { user, input, shown, component } = await open([]);
  await user.type(input, 'qwertzuiop{Enter}');
  expect((await screen.findByRole('alert')).textContent).toContain('Cette langue est inconnue');
  expect(component.commit()).toBe(false);
  expect(shown()).toEqual([]);
  await user.clear(input);
  expect(screen.queryByRole('alert')).toBeNull();
  expect(component.commit()).toBe(true);
});

it('shows an unknown language, that can be removed', async () => {
  const { user, shown } = await open(['elvish', 'fra']);
  expect(shown().map((name) => name!.trim())).toEqual(['elvish (inconnue)', 'français']);
  await user.click(screen.getByRole('button', { name: 'Retirer elvish (inconnue)' }));
  expect(shown().map((name) => name!.trim())).toEqual(['français']);
});

it('takes several languages when proposals are reviewed', async () => {
  const user = userEvent.setup();
  const edit = vi.spyOn(api, 'editBook').mockResolvedValue(undefined as never);
  const onSaved = vi.fn();
  const book = { id: 'b', library_id: 'l', type: 'book', authors: [], tags: [], languages: [] };
  const answer = { matched: null, cover: null, proposals: { languages: ['fra'] } };
  render(ProposalReview, {
    book: { ...book, identifiers: [] } as unknown as BookRecord,
    sources: [{ id: 'open_library', name: 'Open Library' }],
    states: { open_library: { asking: false, answer: answer as unknown as Answer } },
    onSaved,
  });
  await user.click(screen.getByRole('radio', { name: 'français' }));
  const input = screen.getByLabelText('Langues');
  const save = screen.getByRole('button', { name: /\(1\)$/ });
  await user.type(input, 'qwertzuiop');
  await user.click(save);
  expect(screen.getByRole('alert').textContent).toContain('Cette langue est inconnue');
  expect(edit).not.toHaveBeenCalled();
  await user.clear(input);
  await user.type(input, 'anglais');
  await user.click(save);
  expect(edit).toHaveBeenCalledWith('b', {
    languages: ['fra', 'eng'],
    // One of them comes from there.
    taken: [{ source: 'open_library', url: undefined, fields: ['languages'] }],
  });
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
});
