import type { Page } from '@playwright/test';
import { epub, pdf } from './books';
import { expect, Person, test, unique } from './fixtures';

// A library that disappears until the password is given again.

interface Home {
  person: Person;
  password: string;
  open: string;
  secret: string;
}

const it = test.extend<{ home: Home }>({
  home: async ({ page, language, newAccount }, use) => {
    const account = await newAccount();
    const person = new Person(page, language);
    await person.signIn(account);
    const [open, secret] = [unique('Ordinary'), unique('Secret')];
    await person.createLibrary(open);
    await person.addBooks(epub('Plain Book', 'Ann'));
    await person.createLibrary(secret);
    await person.addBooks(epub('Quiet Book', 'Bob'), pdf('Quiet pages'));
    await expect(person.books).toHaveCount(2);
    await use({ person, password: account.password, open, secret });
    expect(person.refused).toEqual([]);
  },
});

/** The page loads again: nothing of what it had stays. */
async function again(page: Page, action: () => Promise<unknown>): Promise<void> {
  const loaded = page.waitForEvent('load');
  await action();
  await loaded;
}

async function hide({ person }: Home): Promise<void> {
  await person.menu('manage', 'hidden_hide');
  const dialog = person.dialog(person.t('hidden_hide'));
  const button = dialog.getByRole('button', { name: person.t('hidden_hide_do'), exact: true });
  await again(person.page, () => button.click());
}

async function show({ person, password }: Home): Promise<void> {
  await person.menu('account', 'hidden_show');
  const dialog = person.dialog(person.t('hidden_show'));
  await dialog.getByLabel(person.t('password'), { exact: true }).fill(password);
  await dialog.getByRole('button', { name: person.t('hidden_show_do'), exact: true }).click();
  await expect(dialog).toHaveCount(0);
}

const inSidebar = ({ person }: Home, name: string) =>
  person.page.locator('.sidebar .nav__item', { hasText: name });

async function choose(home: Home, name: string): Promise<void> {
  await home.person.openSidebar();
  await inSidebar(home, name).click();
  await expect(home.person.heading(name)).toBeVisible();
}

async function read({ person }: Home, title: string): Promise<void> {
  const record = await person.open(title);
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
}

/** Neither the page nor what it keeps tells of the library. */
async function expectNothing(home: Home, page = home.person.page): Promise<void> {
  await expect(page.locator('.sidebar .nav__item', { hasText: home.open })).toHaveCount(1);
  await expect(page.locator('body')).not.toContainText(home.secret);
  await expect(page.locator('body')).not.toContainText('Quiet');
  await expect(page.locator('.hide-now')).toHaveCount(0);
}

it('a hidden library comes back with the password only', async ({ home }) => {
  const { person } = home;
  const { page } = person;
  await hide(home);
  await expectNothing(home);
  await page.reload();
  await expectNothing(home);

  await person.menu('account', 'hidden_show');
  const dialog = person.dialog(person.t('hidden_show'));
  const field = dialog.getByLabel(person.t('password'), { exact: true });
  await field.fill('something else');
  await field.press('Enter');
  await expect(dialog.getByText(person.t('rejected_wrong_password'))).toBeVisible();
  await expectNothing(home);
  await field.fill(home.password);
  await field.press('Enter');
  await expect(dialog).toHaveCount(0);
  await person.openSidebar();
  await expect(inSidebar(home, home.secret).getByRole('img')).toHaveAccessibleName(
    person.t('hidden_mark'),
  );
  await inSidebar(home, home.secret).click();
  await expect(person.heading(home.secret)).toBeVisible();
  await expect(person.books).toHaveCount(2);

  // With the button, for those who have no keyboard.
  await again(page, () => page.locator('.hide-now').click());
  await expectNothing(home);

  await show(home);
  await choose(home, home.secret);
  await person.menu('manage', 'hidden_stop');
  await expect(page.locator('.hide-now')).toHaveCount(0);
  await page.reload();
  await expect(person.heading(home.secret)).toBeVisible();
});

it('one key hides them, whatever is on screen', async ({ home }) => {
  const { person } = home;
  const { page } = person;
  await hide(home);
  const press = () => again(page, () => page.keyboard.press('F8'));

  // From the list.
  await show(home);
  await choose(home, home.secret);
  await press();
  await expectNothing(home);

  // From a search, with the focus in its field.
  await show(home);
  await choose(home, home.secret);
  const search = page.getByRole('searchbox');
  await search.fill('Quiet');
  await expect(page.locator('main')).toContainText('Quiet Book');
  await press();
  await expectNothing(home);
  await expect(search).toHaveValue('');

  // From a form with changes that are not saved, without a question.
  await show(home);
  await choose(home, home.secret);
  const record = await person.open('Quiet Book');
  await record.getByRole('button', { name: person.t('edit_metadata'), exact: true }).click();
  const title = page.getByLabel(person.t('book_title'), { exact: true }).last();
  await title.fill('Quiet draft');
  await press();
  await expectNothing(home);

  // While reading, from the text itself, which is in a frame.
  await show(home);
  await choose(home, home.secret);
  await read(home, 'Quiet Book');
  const text = page.frameLocator('.reader__epub iframe').getByRole('heading').first();
  await expect(text).toBeVisible();
  await text.click();
  await press();
  await expectNothing(home);
  await page.goBack().catch(() => null);
  await expect(page.locator('body')).not.toContainText('Quiet');
  await page.goto('/');

  // The same for a PDF.
  await show(home);
  await choose(home, home.secret);
  await read(home, 'Quiet pages');
  await expect(page.locator('canvas').first()).toBeVisible();
  await press();
  await expectNothing(home);
});

it('all the tabs hide them, and a book moves out of sight', async ({ home, context }) => {
  const { person } = home;
  const { page } = person;
  await hide(home);
  const other = await context.newPage();
  await other.goto('/');
  await expectNothing(home, other);
  await show(home);
  // The other tab learns it.
  const there = other.locator('.sidebar .nav__item', { hasText: home.secret });
  await expect(there).toHaveCount(1);

  await choose(home, home.open);
  const record = await person.open('Plain Book');
  await record.getByRole('button', { name: person.t('move_to') }).click();
  const move = person.dialog(person.t('move_to'));
  await move.getByRole('button', { name: home.secret }).click();
  await expect(person.books).toHaveCount(0);

  const loaded = other.waitForEvent('load');
  await again(page, () => page.keyboard.press('F8'));
  await loaded;
  await expectNothing(home);
  await expectNothing(home, other);
  await expect(page.locator('body')).not.toContainText('Plain Book');
});

it('they hide by themselves, but not what someone reads', async ({ home }) => {
  const { person } = home;
  const { page } = person;
  await hide(home);
  // The server says that the delay is about to end; its own tests cover the delay itself.
  let isOver = false;
  await page.route('**/api/me/hidden/*', async (route) => {
    const answer = await route.fetch();
    if (route.request().url().endsWith('/hide')) return route.fulfill({ response: answer });
    const state = await answer.json();
    if (isOver) {
      // Only what is open stays.
      state.seconds_left = null;
      if (!state.here) state.libraries = [];
    } else if (state.seconds_left) {
      state.seconds_left = 2;
    }
    await route.fulfill({ response: answer, json: state });
  });
  await show(home);
  await choose(home, home.secret);
  isOver = true;
  await page.waitForResponse('**/api/me/hidden/open');
  await expect(person.books).toHaveCount(2);
  await expect(page.locator('.hide-now')).toBeVisible();
  // Another library is chosen: the page forgets this one.
  await person.openSidebar();
  await again(page, () => inSidebar(home, home.open).click());
});
