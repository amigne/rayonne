// What people write is never lost without a word.
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import App from '../src/App.svelte';
import AccountDialog from '../src/components/AccountDialog.svelte';
import AddBookDialog from '../src/components/AddBookDialog.svelte';
import ArticlesDialog from '../src/components/ArticlesDialog.svelte';
import Contents from '../src/components/Contents.svelte';
import Detail from '../src/components/Detail.svelte';
import InvitationForm from '../src/components/InvitationForm.svelte';
import Modal from '../src/components/Modal.svelte';
import NewLibraryDialog from '../src/components/NewLibraryDialog.svelte';
import Notices from '../src/components/Notices.svelte';
import PreferencesDialog from '../src/components/PreferencesDialog.svelte';
import RatingRow from '../src/components/RatingRow.svelte';
import ProposalsDialog from '../src/components/ProposalsDialog.svelte';
import Reader from '../src/components/Reader.svelte';
import UnsavedDialog from '../src/components/UnsavedDialog.svelte';
import { api, ApiError, getToken, setToken, type Account, type BookRecord } from '../src/lib/api';
import { messages } from '../src/lib/i18n';
import { notices } from '../src/lib/notices.svelte';
import { unsaved } from '../src/lib/unsaved.svelte';
import { Upload } from '../src/lib/upload.svelte';
import { html } from './text';

const down = new ApiError(502, 'bad_gateway', 'Bad gateway');
/** An answer that comes when the test wants it. */
function later<T>() {
  let answer!: (value: T) => void;
  let refuse!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => ([answer, refuse] = [yes, no]));
  return { promise, answer, refuse };
}
const record = (id: string, title: string, more: Partial<BookRecord> = {}): BookRecord =>
  ({
    id,
    title,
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
    origins: {},
    completion: { state: 'done', doubts: [], origins: {} },
    can_write: true,
    status: 'unread',
    ...more,
  }) as unknown as BookRecord;

const button = (name: string | RegExp) => screen.getByRole('button', { name });
const question = () => screen.queryByRole('dialog', { name: 'Modifications non enregistrées' });

beforeEach(() => {
  // jsdom has no animations.
  Element.prototype.animate = (() => ({ cancel() {}, finished: Promise.resolve() })) as never;
  vi.stubGlobal(
    'fetch',
    vi.fn(() => Promise.reject(new TypeError('offline'))),
  );
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  notices.clear();
});

describe('a dialog', () => {
  it('stays open when a click started inside it', () => {
    const onClose = vi.fn();
    render(Modal, { title: 'A', onClose, children: html('<p><input aria-label="Name" /></p>') });
    const backdrop = document.querySelector('.backdrop')!;
    // Text is selected, and the button of the mouse released outside.
    fireEvent.pointerDown(screen.getByLabelText('Name'));
    fireEvent.click(backdrop);
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.pointerDown(backdrop);
    fireEvent.click(backdrop);
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('asks before it loses changes, whatever closes it', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(NewLibraryDialog, { onClose, onCreated: vi.fn() });
    await user.keyboard('Essays');
    for (const close of [
      () => user.keyboard('{Escape}'),
      () => user.click(button('Fermer')),
      () => user.click(document.querySelector('.backdrop')!),
    ]) {
      await close();
      expect(question()).not.toBeNull();
      // Escape only closes the question.
      await user.keyboard('{Escape}');
      expect(question()).toBeNull();
    }
    expect(onClose).not.toHaveBeenCalled();
    await user.keyboard('{Escape}');
    await user.click(button('Abandonner les modifications'));
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('closes at once when nothing would be lost', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(NewLibraryDialog, { onClose, onCreated: vi.fn() });
    await user.keyboard('E{Backspace}{Escape}');
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('counts a name that is typed but not added yet', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(ArticlesDialog, { bookId: 'b', articles: [], onClose, onSaved: vi.fn() });
    await user.type(screen.getByLabelText('Auteurs'), 'Vera');
    await user.keyboard('{Escape}');
    expect(question()).not.toBeNull();
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe('what is shown only once', () => {
  const me = { id: 'u', email: 'a@example.org', name: '', tokens_ending: [] } as never;
  const secret = () => screen.queryByRole('dialog', { name: 'Avant de fermer' });
  let onClose: ReturnType<typeof vi.fn<() => void>>;

  beforeEach(() => {
    vi.spyOn(api, 'libraries').mockResolvedValue({ libraries: [] } as never);
    vi.spyOn(api, 'tokens').mockResolvedValue({ tokens: [] } as never);
    vi.spyOn(api, 'secondFactor').mockResolvedValue({ enabled: true, recovery_codes: 1 } as never);
    onClose = vi.fn<() => void>();
    render(PreferencesDialog, { user: me, onUser: vi.fn(), onClose });
  });

  it('a token is not lost before it is copied', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'createToken').mockResolvedValue({ id: 't', name: 'Phone', token: 'abc' });
    await user.type(screen.getByLabelText('Nouveau jeton, pour :'), 'Phone');
    await user.click(button('Créer'));
    await screen.findByText('abc');
    await user.keyboard('{Escape}');
    expect(secret()).not.toBeNull();
    await user.click(button('Rester ici'));
    const shown = screen.getByText('abc').parentElement!;
    await user.click(within(shown).getByRole('button', { name: 'Copier' }));
    await within(shown).findByRole('button', { name: 'Copié' });
    await user.keyboard('{Escape}');
    expect(secret()).toBeNull();
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('a second token does not hide the first one', async () => {
    const user = userEvent.setup();
    const create = vi.spyOn(api, 'createToken');
    for (const name of ['abc', 'def']) {
      create.mockResolvedValueOnce({ id: name, name, token: name.repeat(2) });
      await user.type(screen.getByLabelText('Nouveau jeton, pour :'), name);
      await user.click(button('Créer'));
      await screen.findByText(name.repeat(2));
    }
    const shown = screen.getByText('abcabc').parentElement!;
    // Copying one is not copying the other.
    await user.click(within(shown).getByRole('button', { name: 'Copier' }));
    await user.keyboard('{Escape}');
    expect(secret()).not.toBeNull();
  });

  it('recovery codes are not lost before they are kept', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'renewRecoveryCodes').mockResolvedValue({ recovery_codes: ['one', 'two'] });
    await user.click(await screen.findByRole('button', { name: 'Nouveaux codes de secours' }));
    await user.type(screen.getByLabelText('Votre mot de passe, pour confirmer'), 'secret{Enter}');
    await screen.findByText('one');
    // Nothing tells whether the download worked.
    vi.stubGlobal('URL', { createObjectURL: () => 'blob:', revokeObjectURL: () => {} });
    vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    await user.click(button('Télécharger'));
    await user.keyboard('{Escape}');
    expect(secret()).not.toBeNull();
    await user.click(button('Fermer quand même'));
    expect(onClose).toHaveBeenCalledOnce();
  });
});

describe('what is shown only once, elsewhere', () => {
  const account = {
    id: 'a',
    email: 'a@example.org',
    name: null,
    is_global_admin: false,
    active: true,
  } as Account;
  const link = { link: 'https://x/?password=1', hours: 24, email_failed: false };

  it('a link to choose a password asks before its dialog closes, unless it was sent', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    const give = vi.spyOn(api, 'givePasswordLink');
    give.mockResolvedValue({ ...link, email_sent: false });
    render(AccountDialog, { account, own: false, onClose, onChanged: vi.fn() });
    await user.click(button('Créer un lien de mot de passe'));
    await screen.findByText(link.link);
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog', { name: 'Avant de fermer' })).not.toBeNull();
    await user.click(button('Rester ici'));
    give.mockResolvedValue({ ...link, link: 'https://x/?password=2', email_sent: true });
    await user.click(button('Créer un lien de mot de passe'));
    await screen.findByText('https://x/?password=2');
    await user.keyboard('{Escape}');
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('the link of an invitation stays until it is copied', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'libraries').mockResolvedValue({ libraries: [] } as never);
    vi.spyOn(api, 'createInvitation').mockImplementation(async ({ email }) => ({
      accept_url: `https://x/${email}`,
      email_sent: false,
      email_failed: false,
    }));
    render(InvitationForm);
    for (const email of ['a@example.org', 'b@example.org']) {
      await user.type(screen.getByLabelText(messages.fr.account_email), email);
      await user.click(button(messages.fr.send_invite));
      await screen.findByText(`https://x/${email}`);
    }
    expect(screen.queryByText('https://x/a@example.org')).not.toBeNull();
    expect(unsaved.loss).toBe('secret');
    for (const copy of screen.getAllByRole('button', { name: 'Copier' })) await user.click(copy);
    await waitFor(() => expect(unsaved.any).toBe(false));
  });
});

describe('the articles of an issue', () => {
  const issue = record('a', 'Science', { type: 'magazine' });
  const props = { book: issue, readable: [], onRead: vi.fn(), onChanged: vi.fn() };
  const add = () => screen.queryByRole('button', { name: 'Ajouter des articles' });

  it('cannot be replaced when they could not be loaded', async () => {
    const contents = vi.spyOn(api, 'contents').mockRejectedValueOnce(down);
    render(Contents, props);
    expect(add()).toBeNull();
    expect((await screen.findByRole('alert')).textContent).toContain(
      'Le contenu n’a pas pu être chargé.',
    );
    expect(add()).toBeNull();
    contents.mockResolvedValue({ chapters: [], articles: [] });
    await userEvent.click(button('Réessayer'));
    await waitFor(() => expect(add()).not.toBeNull());
    expect(screen.queryByRole('alert')).toBeNull();
  });

  it('are never those of another issue', async () => {
    const first = later<never>();
    vi.spyOn(api, 'contents')
      .mockReturnValueOnce(first.promise)
      .mockResolvedValue({ chapters: [], articles: [] });
    const { rerender } = render(Contents, props);
    await rerender({ ...props, book: record('b', 'Nature', { type: 'magazine' }) });
    await waitFor(() => expect(add()).not.toBeNull());
    first.answer({ chapters: [], articles: [{ title: 'Moons', authors: [] }] } as never);
    await first.promise;
    expect(screen.queryByText('Moons')).toBeNull();
  });
});

describe('the record of a document', () => {
  const props = {
    bookId: 'a',
    onRead: vi.fn(),
    onClose: vi.fn(),
    onChanged: vi.fn(),
    onOpen: vi.fn(),
    onPublication: vi.fn(),
  };

  it('is not replaced by a late answer about another one', async () => {
    const [first, second] = [later<BookRecord>(), later<BookRecord>()];
    vi.spyOn(api, 'book').mockImplementation((id) => (id === 'a' ? first : second).promise);
    vi.spyOn(api, 'contents').mockResolvedValue({ chapters: [], articles: [] });
    const { rerender } = render(Detail, props);
    await rerender({ ...props, bookId: 'b' });
    second.answer(record('b', 'Persuasion'));
    await screen.findByRole('dialog', { name: 'Persuasion' });
    first.answer(record('a', 'Emma'));
    await first.promise;
    await new Promise((done) => setTimeout(done));
    expect(screen.queryByRole('dialog', { name: 'Emma' })).toBeNull();
    expect(screen.queryByRole('dialog', { name: 'Persuasion' })).not.toBeNull();
  });

  it('tells why it could not be read again after a change', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'contents').mockResolvedValue({ chapters: [], articles: [] });
    const has = { has_cover: true, previous_cover: true };
    const read = vi.spyOn(api, 'book').mockResolvedValueOnce(record('a', 'Emma', has));
    vi.spyOn(api, 'previousCover').mockResolvedValue(undefined as never);
    render(Detail, props);
    const back = await screen.findByRole('button', { name: /couverture précédente/i });
    read.mockRejectedValue(down);
    await user.click(back);
    expect((await screen.findByText(/ne répond pas/)).textContent).toBeTruthy();
    expect(screen.queryByRole('dialog', { name: 'Emma' })).not.toBeNull();
  });

  it('shows the day of publication, which some browsers only read alone', async () => {
    vi.spyOn(api, 'contents').mockResolvedValue({ chapters: [], articles: [] });
    // As the server gives it. Safari does not know this form.
    const pubdate = '1843-10-01 00:00:00+00';
    vi.spyOn(api, 'book').mockResolvedValue(record('a', 'Emma', { pubdate }));
    const strict = class extends Date {
      constructor(...at: [number | string]) {
        super(...at);
        if (String(at[0]).includes(' ')) this.setTime(NaN);
      }
    };
    vi.stubGlobal('Date', strict);
    render(Detail, props);
    await screen.findByText('1 octobre 1843');
  });
});

describe('what is typed in a record', () => {
  const doubts = [{ field: 'publisher', reason: 'alone', choices: [] }];
  const props = {
    bookId: 'a',
    onRead: vi.fn(),
    onClose: vi.fn<() => void>(),
    onChanged: vi.fn(),
    onOpen: vi.fn<(id: string) => void>(),
    onPublication: vi.fn(),
  };
  beforeEach(() => {
    vi.spyOn(api, 'contents').mockResolvedValue({ chapters: [], articles: [] });
    props.onClose.mockClear();
    props.onOpen.mockClear();
  });

  it('is asked about before another record, or none, takes its place', async () => {
    const user = userEvent.setup();
    const other = { value: { book: 'b', title: 'Emma, again' }, sources: [] };
    const all = [...doubts, { field: 'record', reason: 'duplicate', choices: [other] }];
    const completion = { state: 'done', doubts: all, origins: {}, pages: {} } as never;
    vi.spyOn(api, 'book').mockResolvedValue(record('a', 'Emma', { completion }));
    render(UnsavedDialog);
    render(Detail, props);
    await user.click(await screen.findByLabelText('Autre valeur'));
    await user.type(screen.getByLabelText(/^Éditeur.*Autre valeur/), 'Murray');
    expect(unsaved.onPage).toBe(true);
    await user.keyboard('{Escape}');
    expect(question()).not.toBeNull();
    await user.click(button('Rester ici'));
    expect(props.onClose).not.toHaveBeenCalled();
    await user.click(button(/Emma, again/));
    expect(question()).not.toBeNull();
    expect(props.onOpen).not.toHaveBeenCalled();
    await user.click(button('Abandonner les modifications'));
    expect(props.onOpen).toHaveBeenCalledWith('b');
  });

  it('does not ask once the answers are saved', async () => {
    const user = userEvent.setup();
    const completion = { state: 'done', doubts, origins: {}, pages: {} } as never;
    vi.spyOn(api, 'book').mockResolvedValue(record('a', 'Emma', { completion }));
    vi.spyOn(api, 'confirmBook').mockResolvedValue(undefined);
    vi.spyOn(api, 'books').mockResolvedValue({ books: [{ id: 'b' }] } as never);
    render(UnsavedDialog);
    render(Detail, props);
    await user.click(await screen.findByLabelText('Autre valeur'));
    await user.type(screen.getByLabelText(/^Éditeur.*Autre valeur/), 'Murray');
    await user.click(button(messages.fr.check_confirm_next));
    await waitFor(() => expect(props.onOpen).toHaveBeenCalledWith('b'));
    expect(question()).toBeNull();
  });

  it('a review is saved when the record closes', async () => {
    const user = userEvent.setup();
    const save = vi.spyOn(api, 'setAppreciation').mockResolvedValue(undefined as never);
    const target = { criterion: 'overall' as const };
    const initial = { rating: 4, review: null, shared: false };
    const row = { bookId: 'a', target, label: 'Note', initial, onSaved: vi.fn() };
    const { unmount } = render(RatingRow, { props: row });
    await user.type(screen.getByRole('textbox'), 'Good');
    unmount();
    await waitFor(() => expect(save).toHaveBeenCalledOnce());
    expect(save).toHaveBeenCalledWith('a', target, { rating: 4, review: 'Good', shared: false });
  });
});

it('the last of two quick ratings is shown, without the error of the first', async () => {
  const user = userEvent.setup();
  const [first, second] = [later<never>(), later<never>()];
  vi.spyOn(api, 'setAppreciation')
    .mockReturnValueOnce(first.promise)
    .mockReturnValueOnce(second.promise);
  const target = { criterion: 'overall' as const };
  render(RatingRow, { props: { bookId: 'a', target, label: 'Note', onSaved: vi.fn() } });
  await user.click(button('3 / 5'));
  await user.click(button('5 / 5'));
  first.refuse(down);
  second.answer(undefined as never);
  await screen.findByText(messages.fr.saved);
  expect(screen.queryByRole('alert')).toBeNull();
  expect(button('5 / 5').getAttribute('aria-pressed')).toBe('true');
});

describe('closing the page', () => {
  const asks = () => {
    const e = new Event('beforeunload', { cancelable: true });
    window.dispatchEvent(e);
    return e.defaultPrevented;
  };

  it('asks during an edit and an upload', async () => {
    const user = userEvent.setup();
    render(App);
    expect(asks()).toBe(false);
    const { unmount } = render(NewLibraryDialog, { onClose: vi.fn(), onCreated: vi.fn() });
    await user.keyboard('Essays');
    expect(asks()).toBe(true);
    unmount();
    expect(asks()).toBe(false);

    const sent = later<never>();
    vi.spyOn(api, 'uploadBook').mockReturnValue(sent.promise);
    const all = new Upload().send('l', { files: [new File(['x'], 'emma.epub')], folders: [] });
    expect(asks()).toBe(true);
    sent.answer({ status: 'created' } as never);
    await all;
    expect(asks()).toBe(false);
  });
});

it('an invitation opened by someone who is signed in is explained', async () => {
  const user = userEvent.setup();
  setToken('abc');
  history.replaceState({}, '', '/?invite=xyz');
  vi.spyOn(api, 'me').mockResolvedValue({
    id: 'u',
    email: 'a@example.org',
    tokens_ending: [],
  } as never);
  render(App);
  expect((await screen.findByRole('alert')).textContent).toContain('a@example.org');
  expect(window.location.search).toBe('?invite=xyz');
  await user.click(within(screen.getByRole('alert')).getByRole('button', { name: 'Retour' }));
  expect(window.location.search).toBe('');
});

describe('the articles of an issue', () => {
  it('stay while they are typed, when the document changes', async () => {
    const user = userEvent.setup();
    const book = { ...record('a', 'Le Soir'), type: 'newspaper', can_write: true } as BookRecord;
    const load = vi.spyOn(api, 'contents').mockResolvedValue({ chapters: [], articles: [] });
    const props = { readable: [], onRead: vi.fn(), onChanged: vi.fn() };
    const { rerender } = render(Contents, { ...props, book });
    await user.click(await screen.findByRole('button', { name: 'Ajouter des articles' }));
    const field = (): HTMLInputElement => screen.getAllByRole<HTMLInputElement>('textbox')[0];
    await user.type(field(), 'Une grève');
    load.mockRejectedValueOnce(down);
    // A file was added.
    await rerender({ ...props, book: { ...book } });
    await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
    await screen.findByText(/Le contenu n’a pas pu être chargé/);
    expect(field().value).toBe('Une grève');
  });
});

describe('the notes of a reader', () => {
  const noted = {
    id: 'n',
    format: 'CBZ',
    location: { page: 0 },
    excerpt: null,
    note: 'Before',
    color: 'blue',
    shared: false,
  };
  const props = { bookId: 'a', format: 'CBZ', onBack: vi.fn() };

  beforeEach(() => {
    vi.spyOn(api, 'comicPages').mockResolvedValue({ pages: 3 } as never);
    vi.spyOn(api, 'getPosition').mockResolvedValue({ position: null } as never);
    vi.spyOn(api, 'readerSettings').mockResolvedValue({ settings: null } as never);
    vi.spyOn(api, 'putPosition').mockReturnValue(undefined as never);
    // The pages stay on their way.
    vi.stubGlobal('fetch', () => new Promise(() => {}));
  });

  it('are kept on screen when they could not be saved', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'annotations').mockResolvedValue({ annotations: [noted], shared: [] } as never);
    const save = vi.spyOn(api, 'updateAnnotation').mockRejectedValueOnce(down);
    render(Reader, props);
    const panel = () => user.click(button(/Annotations/));
    await screen.findByRole('button', { name: /Annotations.*\(1\)/ });
    await panel();
    const field = () => screen.getByRole<HTMLInputElement>('textbox');
    await user.clear(field());
    await user.type(field(), 'After');
    await user.tab();
    await screen.findByText(/Cette note n’est pas enregistrée./);
    // Also when the panel was closed.
    await panel();
    await panel();
    expect(field().value).toBe('After');
    save.mockResolvedValue(undefined as never);
    await user.click(button('Réessayer'));
    await waitFor(() => expect(screen.queryByText(/n’est pas enregistrée/)).toBeNull());
    expect(save).toHaveBeenLastCalledWith('n', { note: 'After', color: 'blue' });
    expect(field().value).toBe('After');
  });

  it('are shared with what was just typed', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'annotations').mockResolvedValue({ annotations: [noted], shared: [] } as never);
    const typed = later<never>();
    const save = vi.spyOn(api, 'updateAnnotation').mockReturnValueOnce(typed.promise);
    save.mockResolvedValue(undefined as never);
    render(Reader, props);
    await user.click(await screen.findByRole('button', { name: /Annotations.*\(1\)/ }));
    await user.type(screen.getByRole('textbox'), ' and after');
    await user.click(screen.getByRole('checkbox', { name: /Partager/ }));
    const note = 'Before and after';
    await waitFor(() =>
      expect(save).toHaveBeenLastCalledWith('n', { note, color: 'blue', shared: true }),
    );
    expect(screen.getByRole<HTMLInputElement>('textbox').value).toBe(note);
  });

  it('are given back in a message when the reader is closed', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'annotations').mockResolvedValue({ annotations: [noted], shared: [] } as never);
    const answer = later<never>();
    vi.spyOn(api, 'updateAnnotation').mockReturnValue(answer.promise);
    const { unmount } = render(Reader, props);
    await user.click(await screen.findByRole('button', { name: /Annotations.*\(1\)/ }));
    await user.type(screen.getByRole('textbox'), ' and after');
    await user.tab();
    unmount();
    answer.refuse(down);
    await waitFor(() => expect(notices.list).toHaveLength(1));
    expect(notices.list[0].text).toContain('Before and after');
  });

  it('are sent again, then given back, when the panel was closed before the reader', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'annotations').mockResolvedValue({ annotations: [noted], shared: [] } as never);
    const save = vi.spyOn(api, 'updateAnnotation').mockRejectedValue(down);
    const { unmount } = render(Reader, props);
    const panel = await screen.findByRole('button', { name: /Annotations.*\(1\)/ });
    await user.click(panel);
    await user.type(screen.getByRole('textbox'), ' and after');
    await user.tab();
    await screen.findByText(/Cette note n’est pas enregistrée./);
    await user.click(panel);
    unmount();
    await waitFor(() => expect(notices.list).toHaveLength(1));
    expect(notices.list[0].text).toContain('Before and after');
    expect(save).toHaveBeenCalledTimes(2);
  });

  it('hold nothing back once their passage is deleted', async () => {
    const user = userEvent.setup();
    vi.spyOn(api, 'annotations').mockResolvedValue({ annotations: [noted], shared: [] } as never);
    vi.spyOn(api, 'updateAnnotation').mockRejectedValue(down);
    vi.spyOn(api, 'deleteAnnotation').mockResolvedValue(undefined as never);
    render(Reader, props);
    await user.click(await screen.findByRole('button', { name: /Annotations.*\(1\)/ }));
    await user.type(screen.getByRole('textbox'), ' and after');
    await user.tab();
    await screen.findByText(/Cette note n’est pas enregistrée./);
    expect(unsaved.onPage).toBe(true);
    await user.click(button('Supprimer'));
    await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: 'Supprimer' }));
    await waitFor(() => expect(unsaved.onPage).toBe(false));
  });

  it('are not said to be missing when they could not be loaded', async () => {
    const user = userEvent.setup();
    const load = vi.spyOn(api, 'annotations').mockRejectedValueOnce(down);
    render(Reader, props);
    await screen.findByText(/Vos annotations n’ont pas pu être chargées./);
    await user.click(button(/Annotations/));
    expect(screen.queryByText('Aucune annotation.')).toBeNull();
    load.mockResolvedValue({ annotations: [noted], shared: [] } as never);
    await user.click(button('Réessayer'));
    await screen.findByRole('button', { name: /Annotations.*\(1\)/ });
    expect(screen.queryByText(/n’ont pas pu être chargées/)).toBeNull();
  });
});

describe('when the page loads', () => {
  it('only a session that is over signs out', async () => {
    setToken('abc');
    localStorage.setItem('rayonne_last_libraries', 'kept');
    const me = vi.spyOn(api, 'me').mockRejectedValueOnce(down);
    render(App);
    expect((await screen.findByRole('alert')).textContent).toContain(
      'Le serveur ne répond pas comme prévu.',
    );
    expect(getToken()).toBe('abc');
    me.mockRejectedValueOnce(new TypeError('Failed to fetch'));
    await userEvent.click(button('Réessayer'));
    await screen.findByRole('alert');
    expect(getToken()).toBe('abc');
    expect(localStorage.getItem('rayonne_last_libraries')).toBe('kept');
    me.mockRejectedValueOnce(new ApiError(401, 'signed_out', 'Signed out'));
    await userEvent.click(button('Réessayer'));
    await screen.findByLabelText('Mot de passe');
    expect(getToken()).toBeNull();
    // Nor what they looked at last, which the next person would find.
    expect(localStorage.getItem('rayonne_last_libraries')).toBeNull();
  });
});

it('someone who could not sign out is told so', async () => {
  setToken('abc');
  const me = { id: 'u', email: 'a@example.org', name: '', tokens_ending: [] } as never;
  vi.spyOn(api, 'me').mockResolvedValue(me);
  vi.spyOn(api, 'logout').mockRejectedValue(new TypeError('Failed to fetch'));
  render(App);
  await userEvent.click(await screen.findByRole('button', { name: /Compte/ }));
  await userEvent.click(await screen.findByRole('menuitem', { name: 'Se déconnecter' }));
  await screen.findByText(/Vous êtes toujours connecté/);
  expect(getToken()).toBe('abc');
});

it('what was taken from a source is not lost without a question', async () => {
  const user = userEvent.setup();
  const onClose = vi.fn();
  const sources = [
    { id: 'bnf', name: 'BnF', server: 'bnf.fr', languages: [] },
  ] as BookRecord['sources'];
  const book = record('b', 'Emma', { sources });
  const proposals = { publisher: 'Archipoche' };
  const answer = { matched: null, cover: null, proposals };
  vi.spyOn(api, 'proposals').mockResolvedValue(answer as never);
  render(ProposalsDialog, { book, onClose, onSaved: vi.fn() } as never);
  await user.click(button('Chercher'));
  await user.click(await screen.findByRole('radio', { name: 'Archipoche' }));
  await user.keyboard('{Escape}');
  expect(question()).not.toBeNull();
  expect(onClose).not.toHaveBeenCalled();
});

it('the failures of an upload are shown once its dialog is closed', async () => {
  const user = userEvent.setup();
  const answer = later<never>();
  vi.spyOn(api, 'uploadBook').mockReturnValue(answer.promise);
  render(Notices);
  const { unmount } = render(AddBookDialog, {
    libraryId: 'l',
    onClose: vi.fn(),
    onUploaded: vi.fn(),
  });
  await user.upload(document.querySelector('input')!, new File(['x'], 'emma.epub'));
  expect(notices.list).toHaveLength(0);
  unmount();
  await screen.findByText('emma.epub');
  answer.refuse(down);
  await screen.findByText(/^Échec/);
});
