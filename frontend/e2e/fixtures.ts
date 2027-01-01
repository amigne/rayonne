import { randomBytes } from 'node:crypto';
import {
  test as base,
  expect,
  type APIRequestContext,
  type BrowserContext,
  type Locator,
  type Page,
} from '@playwright/test';
import { messages, type Locale } from '../src/lib/i18n';
import type { Sample } from './books';

export interface Options {
  /** The language in which the journeys are made. */
  language: Locale;
}

export interface Account {
  email: string;
  password: string;
}

type Role = 'role_read' | 'role_read_write' | 'role_admin';

/** Different each time: all tests share a server. */
export const unique = (name: string): string => `${name} ${randomBytes(4).toString('hex')}`;
export const newEmail = (): string => `${randomBytes(6).toString('hex')}@example.org`;
export const newPassword = (): string => randomBytes(12).toString('hex');

export const administrator = (): Account => ({
  email: process.env.E2E_EMAIL!,
  password: process.env.E2E_PASSWORD!,
});

/** Someone who uses the interface in a browser. */
export class Person {
  /** What the browser refused, because of the headers of the server. */
  readonly refused: string[] = [];

  constructor(
    readonly page: Page,
    private language: Locale,
  ) {
    page.on('console', (message) => {
      const text = message.text();
      if (text.includes('Content Security Policy')) this.refused.push(text);
    });
  }

  /** A text of the interface. */
  t(key: string): string {
    const text = messages[this.language][key];
    if (!text) throw new Error(`no text for ${key}`);
    return text;
  }

  button(key: string) {
    return this.page.getByRole('button', { name: this.t(key), exact: true });
  }

  dialog(name: string) {
    return this.page.getByRole('dialog', { name, exact: true });
  }

  heading(name: string) {
    return this.page.getByRole('heading', { name, exact: true });
  }

  async fillSignIn({ email, password }: Account): Promise<void> {
    await this.page.getByLabel(this.t('email')).fill(email);
    await this.page.getByLabel(this.t('password')).fill(password);
    await this.button('sign_in').click();
  }

  async signIn(account: Account): Promise<void> {
    await this.page.goto('/');
    await this.fillSignIn(account);
    await expect(this.button('account')).toBeVisible();
  }

  /** Chooses a language in the preferences, for the texts that follow too. */
  async chooseLanguage(language: Locale): Promise<void> {
    await this.menu('account', 'preferences');
    const name = language === 'fr' ? 'Français' : 'English';
    await this.page.getByRole('button', { name, exact: true }).click();
    this.language = language;
    const preferences = this.dialog(this.t('preferences'));
    await preferences.getByRole('button', { name: this.t('close'), exact: true }).click();
    await expect(preferences).toBeHidden();
  }

  async menu(button: string, item: string): Promise<void> {
    await this.button(button).click();
    await this.page.getByRole('menuitem', { name: this.t(item), exact: true }).click();
  }

  /** The page is loaded again after it. */
  async signOut(): Promise<void> {
    const loaded = this.page.waitForEvent('load');
    await this.menu('account', 'sign_out');
    await loaded;
  }

  async administer(tab: string): Promise<void> {
    await this.menu('account', 'admin');
    await this.page.getByRole('tab', { name: this.t(`tab_${tab}`), exact: true }).click();
  }

  /** The list of libraries slides over the page on a small screen. */
  async openSidebar(): Promise<void> {
    // Right after a reload, nothing is there yet.
    await this.page.locator('.sidebar').waitFor({ state: 'attached' });
    const toggle = this.page.locator('.nav-toggle');
    if (await toggle.isVisible()) await toggle.click();
  }

  async createLibrary(name: string): Promise<void> {
    await this.openSidebar();
    await this.button('new_library').click();
    const dialog = this.dialog(this.t('new_library'));
    await dialog.getByLabel(this.t('library_name')).fill(name);
    await dialog.getByRole('button', { name: this.t('create'), exact: true }).click();
    await expect(this.heading(name)).toBeVisible();
  }

  /** Adding is only offered to those who can. */
  get addBook() {
    return this.page.getByTitle(this.t('add_book'), { exact: true });
  }

  async addBooks(...books: Sample[]): Promise<void> {
    await this.addBook.click();
    const dialog = this.dialog(this.t('add_book'));
    await dialog.locator('input[type=file]').setInputFiles(books);
    await expect(dialog.getByText(this.t('upload_ok'))).toHaveCount(books.length);
    await dialog.locator('.actions').getByRole('button').click();
    await expect(dialog).toBeHidden();
  }

  /** The books on screen, in the grid. */
  get books() {
    return this.page.locator('.booklist .card__title');
  }

  /** Opens the record of a book. */
  async open(title: string) {
    await this.books.filter({ hasText: title }).click();
    const record = this.dialog(title);
    await expect(record.getByRole('heading', { name: title })).toBeVisible();
    return record;
  }

  async share(email: string, role: Role): Promise<void> {
    await this.menu('manage', 'share_access');
    const dialog = this.dialog(this.t('share_library'));
    // The form moves when the list arrives.
    await expect(dialog.getByRole('listitem').first()).toBeVisible();
    await dialog.getByLabel(this.t('account_email')).fill(email);
    await dialog.locator('form select').selectOption({ label: this.t(role) });
    await dialog.getByRole('button', { name: this.t('add_member'), exact: true }).click();
    await expect(dialog.getByRole('listitem').filter({ hasText: email })).toBeVisible();
  }
}

interface Fixtures {
  /** A new account, already signed in. */
  person: Person;
  /** Someone else, in another browser. */
  newPerson: () => Promise<Person>;
  newAccount: () => Promise<Account>;
}

async function createAccount(request: APIRequestContext, url: string): Promise<Account> {
  const post = async (path: string, data: object, token?: string) => {
    const headers = token ? { authorization: `Bearer ${token}` } : undefined;
    const answer = await request.post(`${url}/api${path}`, { data, headers });
    expect(answer.ok(), `${path}: ${answer.status()}`).toBe(true);
    return answer.json();
  };
  const account = { email: newEmail(), password: newPassword() };
  const invitation = { email: account.email, base_url: url };
  const { accept_url } = await post('/admin/invitations', invitation, process.env.E2E_TOKEN);
  const invited = new URL(accept_url).searchParams.get('invite');
  const { password } = account;
  await post('/auth/accept-invitation', { token: invited, name: 'Reader', password });
  return account;
}

export const test = base.extend<Fixtures & Options>({
  language: ['fr', { option: true }],
  // Only known once the server runs.
  // eslint-disable-next-line no-empty-pattern
  baseURL: async ({}, use) => use(process.env.E2E_URL),
  page: async ({ page }, use) => {
    await use(page);
    // A test can end while one of its routes still waits for the server.
    if (!page.isClosed()) await page.unrouteAll({ behavior: 'ignoreErrors' });
  },
  newAccount: async ({ request, baseURL }, use) => use(() => createAccount(request, baseURL!)),
  newPerson: async ({ browser, language }, use) => {
    const contexts: BrowserContext[] = [];
    const people: Person[] = [];
    await use(async () => {
      const context = await browser.newContext({ locale: language });
      contexts.push(context);
      const person = new Person(await context.newPage(), language);
      people.push(person);
      return person;
    });
    expect(people.flatMap((person) => person.refused)).toEqual([]);
    for (const context of contexts) await context.close();
  },
  person: async ({ page, language, newAccount }, use) => {
    const person = new Person(page, language);
    await person.signIn(await newAccount());
    await use(person);
    expect(person.refused).toEqual([]);
  },
});

export { expect };

/** Opens a record once the server has read the file, which it does in the background. */
export async function openRead(person: Person, title: string, entry: string) {
  const record = person.page.getByRole('dialog');
  await expect(async () => {
    if (await record.isVisible()) {
      await record.getByRole('button', { name: person.t('close') }).click();
      await expect(record).toBeHidden();
    }
    await person.open(title);
    await expect(record.getByRole('button', { name: entry, exact: true })).toBeVisible({
      timeout: 1000,
    });
  }).toPass();
  return record;
}

/** Presses Tab until it is back at the start: everything in a dialog must have been reached. */
export async function goThrough(dialog: Locator): Promise<void> {
  const page = dialog.page();
  await expect(dialog.locator(':focus')).toHaveCount(1);
  // The buttons of the messages over it would be reached too, for as long as they last.
  await expect(page.locator('.notices button')).toHaveCount(0);
  const at = () =>
    dialog.evaluate((panel) => {
      const all = [...panel.querySelectorAll('button, [href], input, select, textarea')];
      const shown = all.filter((e) => e.getClientRects().length && !e.matches(':disabled'));
      return { now: shown.indexOf(document.activeElement!), count: shown.length };
    });
  const { now: first, count } = await at();
  const reached = new Set([first]);
  for (let i = 1; i < count; i++) {
    await page.keyboard.press('Tab');
    reached.add((await at()).now);
  }
  expect([...reached].sort((a, b) => a - b)).toEqual([...Array(count).keys()]);
  await page.keyboard.press('Tab');
  expect((await at()).now).toBe(first);
}
