// What cannot be brought back is only deleted after a question.
import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import AccountDialog from '../src/components/AccountDialog.svelte';
import CatalogueDialog from '../src/components/CatalogueDialog.svelte';
import ChoosePassword from '../src/components/ChoosePassword.svelte';
import Modal from '../src/components/Modal.svelte';
import RatingRow from '../src/components/RatingRow.svelte';
import Reader from '../src/components/Reader.svelte';
import ViewPicker from '../src/components/ViewPicker.svelte';
import { api, type Account } from '../src/lib/api';
import { currentView } from '../src/lib/browse.svelte';
import { html } from './text';

const button = (name: string | RegExp) => screen.getByRole('button', { name });
const nothingLost = { libraries: [], unmanaged: [], confirmation: '' };
const dialog = (name: string) => within(screen.getByRole('dialog', { name }));

beforeEach(() => {
  Element.prototype.animate = (() => ({ cancel() {}, finished: Promise.resolve() })) as never;
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it('a rating with a review', async () => {
  const user = userEvent.setup();
  const clear = vi.spyOn(api, 'deleteAppreciation').mockResolvedValue(undefined as never);
  const props = { bookId: 'b', target: { criterion: 'overall' as const }, label: 'Globale' };
  const review = { rating: 4, review: 'Superbe', shared: false };
  const { unmount } = render(RatingRow, {
    props: { ...props, initial: review, onSaved: vi.fn() },
  });
  await user.click(button('Effacer'));
  await user.click(dialog('Effacer cette note').getByRole('button', { name: 'Annuler' }));
  expect(clear).not.toHaveBeenCalled();
  await user.click(button('Effacer'));
  await user.click(dialog('Effacer cette note').getByRole('button', { name: 'Supprimer' }));
  await waitFor(() => expect(clear).toHaveBeenCalledOnce());
  unmount();
  // Nothing is lost without a review.
  render(RatingRow, {
    props: { ...props, initial: { ...review, review: null }, onSaved: vi.fn() },
  });
  await user.click(button('Effacer'));
  await waitFor(() => expect(clear).toHaveBeenCalledTimes(2));
});

it('a view', async () => {
  const user = userEvent.setup();
  const view = { id: 'v', name: 'Romans', settings: currentView() };
  vi.spyOn(api, 'views').mockResolvedValue({ views: [view] });
  const remove = vi.spyOn(api, 'deleteView').mockResolvedValue(undefined);
  render(ViewPicker, { onShow: vi.fn() });
  await screen.findByRole('option', { name: 'Romans' });
  await user.selectOptions(screen.getByRole('combobox'), 'manage');
  await user.click(button('Supprimer Romans'));
  expect(remove).not.toHaveBeenCalled();
  await user.click(dialog('Supprimer cette vue').getByRole('button', { name: 'Supprimer' }));
  expect(remove).toHaveBeenCalledWith('v');
});

it('a catalogue', async () => {
  const user = userEvent.setup();
  const remove = vi.spyOn(api, 'deleteCatalogue').mockResolvedValue(undefined as never);
  const catalogue = { id: 'c', name: 'À la maison', libraries: [] };
  const onSaved = vi.fn();
  render(CatalogueDialog, { libraries: [], catalogue, onClose: vi.fn(), onShow: vi.fn(), onSaved });
  await user.click(button('Supprimer'));
  expect(remove).not.toHaveBeenCalled();
  await user.click(dialog('Supprimer ce catalogue').getByRole('button', { name: 'Supprimer' }));
  await waitFor(() => expect(onSaved).toHaveBeenCalledWith('', true));
  expect(remove).toHaveBeenCalledWith('c');
});

it('a highlight that has a note', async () => {
  const user = userEvent.setup();
  const noted = {
    id: 'n',
    format: 'CBZ',
    location: { page: 0 },
    excerpt: null,
    note: 'À relire',
    color: 'blue',
    shared: false,
  };
  const annotations = [noted, { ...noted, id: 'o', note: null }];
  vi.spyOn(api, 'annotations').mockResolvedValue({ annotations, shared: [] });
  vi.spyOn(api, 'comicPages').mockResolvedValue({ pages: 3 } as never);
  vi.spyOn(api, 'getPosition').mockResolvedValue({ position: null } as never);
  vi.spyOn(api, 'readerSettings').mockResolvedValue({ settings: null } as never);
  vi.spyOn(api, 'putPosition').mockReturnValue(undefined as never);
  vi.stubGlobal('fetch', () => new Promise(() => {}));
  const remove = vi.spyOn(api, 'deleteAnnotation').mockResolvedValue(undefined);
  render(Reader, { bookId: 'a', format: 'CBZ', onBack: vi.fn() });
  await user.click(await screen.findByRole('button', { name: /Annotations.*\(2\)/ }));
  const [first, second] = screen.getAllByRole('button', { name: 'Supprimer' });
  await user.click(second);
  await waitFor(() => expect(remove).toHaveBeenCalledWith('o'));
  await user.click(first);
  expect(remove).toHaveBeenCalledOnce();
  const question = dialog('Supprimer ce surlignage');
  question.getByText(/À relire/);
  await user.click(question.getByRole('button', { name: 'Supprimer' }));
  await waitFor(() => expect(remove).toHaveBeenCalledWith('n'));
});

const account: Account = {
  id: 'u',
  email: 'a@example.org',
  name: 'Ada',
  is_global_admin: false,
  active: true,
};

it('an account whose libraries nobody else can manage', async () => {
  const user = userEvent.setup();
  const change = vi.spyOn(api, 'changeAccount').mockResolvedValue(undefined);
  const essays = { id: 'l', name: 'Essais', books: 1, people: [] };
  const lost = { libraries: [essays], unmanaged: ['Romans'], confirmation: '' };
  vi.spyOn(api, 'accountDeletion').mockResolvedValue(lost);
  render(AccountDialog, { account, own: false, onClose: vi.fn(), onChanged: vi.fn() });
  await user.click(button('Désactiver'));
  const question = dialog('Désactiver');
  question.getByText('Essais, Romans');
  await user.click(question.getByRole('button', { name: 'Annuler' }));
  expect(change).not.toHaveBeenCalled();
  await user.click(button('Désactiver'));
  await user.click(dialog('Désactiver').getByRole('button', { name: 'Désactiver' }));
  expect(change).toHaveBeenCalledWith('u', { active: false });
});

it('a password link that was not copied stays when the account is saved', async () => {
  const user = userEvent.setup();
  vi.spyOn(api, 'changeAccount').mockResolvedValue(undefined);
  vi.spyOn(api, 'accountDeletion').mockResolvedValue(nothingLost);
  const link = { link: 'https://books.example.org/p', hours: 24, email_sent: false };
  vi.spyOn(api, 'givePasswordLink').mockResolvedValue({ ...link, email_failed: false } as never);
  const onChanged = vi.fn();
  render(AccountDialog, { account, own: false, onClose: vi.fn(), onChanged });
  await user.click(button(/Créer un lien|mot de passe/));
  await screen.findByText(link.link);
  await user.click(button('Enregistrer'));
  expect(onChanged).toHaveBeenLastCalledWith(true, expect.objectContaining({ id: 'u' }));
  await user.click(button('Copier'));
  await user.click(button('Enregistrer'));
  expect(onChanged).toHaveBeenLastCalledWith(true, undefined);
  // These end it.
  await user.type(screen.getByLabelText('Adresse e-mail'), 'x');
  await user.click(button('Enregistrer'));
  expect(screen.queryByText(link.link)).toBeNull();
  await user.click(button(/Créer un lien|mot de passe/));
  await screen.findByText(link.link);
  await user.click(button('Désactiver'));
  expect(onChanged).toHaveBeenLastCalledWith(true, undefined);
  expect(screen.queryByText(link.link)).toBeNull();
});

it('saving an account only sends what was changed in it', async () => {
  const user = userEvent.setup();
  const change = vi.spyOn(api, 'changeAccount').mockResolvedValue(undefined);
  const props = { own: false, onClose: vi.fn(), onChanged: vi.fn() };
  const { rerender } = render(AccountDialog, { ...props, account });
  await user.type(screen.getByLabelText('Nom'), ' Lovelace');
  // Someone else gave them another role meanwhile.
  await rerender({ ...props, account: { ...account, is_global_admin: true } });
  await user.click(button('Enregistrer'));
  expect(change).toHaveBeenLastCalledWith('u', { name: 'Ada Lovelace' });
});

it('activating an account keeps what is typed about it', async () => {
  const user = userEvent.setup();
  vi.spyOn(api, 'changeAccount').mockResolvedValue(undefined);
  vi.spyOn(api, 'accountDeletion').mockResolvedValue(nothingLost);
  const onChanged = vi.fn();
  render(AccountDialog, { account, own: false, onClose: vi.fn(), onChanged });
  await user.click(button('Désactiver'));
  expect(onChanged).toHaveBeenLastCalledWith(true, undefined);
  await user.type(screen.getByLabelText('Nom'), ' Lovelace');
  await user.click(button('Désactiver'));
  expect(onChanged).toHaveBeenLastCalledWith(true, { ...account, active: false });
  expect(screen.getByLabelText<HTMLInputElement>('Nom').value).toBe('Ada Lovelace');
});

it('a password link that is over changes nothing', async () => {
  vi.spyOn(api, 'passwordLink').mockResolvedValue({ valid: false });
  const [onDone, onBack] = [vi.fn(), vi.fn()];
  render(ChoosePassword, { token: 't', onDone, onBack });
  await userEvent.click(await screen.findByRole('button', { name: 'Retour' }));
  expect(onBack).toHaveBeenCalledOnce();
  expect(onDone).not.toHaveBeenCalled();
});

it('a message over a dialog can be reached with the keyboard', async () => {
  const user = userEvent.setup();
  document.body.innerHTML = '<div class="notices"><button>Annuler le déplacement</button></div>';
  render(Modal, { title: 'A', onClose: vi.fn(), children: html('<p><button>Oui</button></p>') });
  const order = [];
  for (let step = 0; step < 4; step += 1) {
    await user.tab();
    order.push(document.activeElement?.textContent?.trim());
  }
  expect(order).toEqual(['Annuler le déplacement', '✕', 'Oui', 'Annuler le déplacement']);
  await user.tab({ shift: true });
  expect(document.activeElement?.textContent).toBe('Oui');
});
