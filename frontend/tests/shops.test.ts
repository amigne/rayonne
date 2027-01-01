import { render, screen, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import Detail from '../src/components/Detail.svelte';
import ProposalReview from '../src/components/ProposalReview.svelte';
import ShopSettings from '../src/components/ShopSettings.svelte';
import { api, type BookRecord, type Shop } from '../src/lib/api';

const shop = (name: string, url: string, languages: string[] = []): Shop => ({
  name,
  url,
  enabled: true,
  languages,
});
const amazon = (site: string, ...languages: string[]) =>
  shop(`Amazon.${site}`, `https://www.amazon.${site}/s?k={query}`, languages);
const offers = [
  { name: 'Amazon.fr', url: 'https://www.amazon.fr/s?k=9782070360024' },
  { name: 'Kobo', url: 'https://www.kobo.com/search?query=9782070360024' },
];
const record = (more: Partial<BookRecord> = {}): BookRecord =>
  ({
    id: 'a',
    title: 'Emma',
    library: 'Novels',
    library_id: 'l',
    type: 'book',
    authors: [],
    roles: {},
    issue: {},
    tags: [],
    languages: [],
    identifiers: [],
    formats: [],
    sources: [],
    custom: [],
    custom_columns: [],
    completion: { state: 'done', doubts: [], origins: {} },
    status: 'unread',
    offers,
    ...more,
  }) as unknown as BookRecord;

beforeEach(() => {
  // jsdom has no animations.
  Element.prototype.animate = (() => ({ cancel() {}, finished: Promise.resolve() })) as never;
  vi.stubGlobal('fetch', () => Promise.reject(new TypeError('offline')));
  vi.spyOn(api, 'contents').mockResolvedValue({ chapters: [], articles: [] });
  vi.spyOn(api, 'languages').mockResolvedValue({
    languages: [
      { code: 'fra', fr: 'français', en: 'French' },
      { code: 'por', fr: 'portugais', en: 'Portuguese' },
    ],
  } as never);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const props = {
  bookId: 'a',
  onRead: vi.fn(),
  onClose: vi.fn(),
  onChanged: vi.fn(),
  onOpen: vi.fn(),
  onPublication: vi.fn(),
};

it('gives the links of a book, that open in another tab', async () => {
  vi.spyOn(api, 'book').mockResolvedValue(record());
  render(Detail, props);
  const user = userEvent.setup();
  await user.click(await screen.findByRole('button', { name: 'Trouver sur…' }));
  const links = screen.getAllByRole('menuitem') as HTMLAnchorElement[];
  expect(links.map((link) => [link.textContent?.trim(), link.href])).toEqual(
    offers.map(({ name, url }) => [name, url]),
  );
  for (const link of links) {
    expect([link.target, link.rel]).toEqual(['_blank', 'noopener noreferrer']);
  }
  expect(document.activeElement).toBe(links[0]);
});

it('has no menu when there is no site', async () => {
  vi.spyOn(api, 'book').mockResolvedValue(record({ offers: [] }));
  render(Detail, props);
  await screen.findByRole('heading', { name: 'Emma' });
  expect(screen.queryByRole('button', { name: 'Trouver sur…' })).toBeNull();
});

it('gives them too when the sources found nothing', () => {
  const sources = [{ id: 's', name: 'Source', server: 'x', language: null }];
  render(ProposalReview, {
    book: record(),
    sources,
    states: { s: { asking: false, answer: { matched: null, proposals: [] } } } as never,
    saving: false,
    onSaved: vi.fn(),
    onEdited: vi.fn(),
  } as never);
  const links = within(screen.getByRole('status')).getAllByRole('link') as HTMLAnchorElement[];
  expect(links.map((link) => link.href)).toEqual(offers.map(({ url }) => url));
});

it('adds a site of Amazon without typing its address', async () => {
  const known = [amazon('fr', 'fra'), amazon('de', 'deu')];
  const settings = { share: 25, source: null, known };
  vi.spyOn(api, 'adminGetAbsent').mockResolvedValue({
    ...settings,
    // Written in another way, this is the same site.
    shops: [shop('Ici', 'https://amazon.fr/s?k={query}', ['fra'])],
  });
  const save = vi
    .spyOn(api, 'adminSetAbsent')
    .mockImplementation(async ({ shops }) => ({ ...settings, shops: shops! }));
  render(ShopSettings);
  const user = userEvent.setup();
  const list = await screen.findByLabelText<HTMLSelectElement>('Site d’Amazon à ajouter');
  expect([...list.options].map((option) => option.text)).toEqual(['…', 'Amazon.de']);
  await user.selectOptions(list, 'Amazon.de');
  await user.click(screen.getByRole('button', { name: 'Ajouter' }));
  expect(screen.queryByLabelText('Site d’Amazon à ajouter')).toBeNull();

  // What is typed as a language counts.
  const languages = screen.getAllByLabelText('En premier pour les livres en');
  await user.type(languages[1], 'portugais');
  await user.click(screen.getByRole('button', { name: 'Enregistrer' }));
  await screen.findByText('Enregistré');
  const [{ shops }] = save.mock.calls[0];
  expect(shops!.map(({ name, languages }) => [name, languages])).toEqual([
    ['Ici', ['fra']],
    ['Amazon.de', ['deu', 'por']],
  ]);
});
