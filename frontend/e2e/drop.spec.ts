import type { Locator, Page } from '@playwright/test';
import { epub, type Sample } from './books';
import { expect, test, unique, type Person } from './fixtures';

/** Drags files over an element, and drops them unless `end` is false. */
async function drop(page: Page, target: Locator, books: Sample[], end = true): Promise<void> {
  const files = books.map(({ name, buffer }) => ({ name, content: buffer.toString('base64') }));
  const dataTransfer = await page.evaluateHandle((files) => {
    const data = new DataTransfer();
    for (const { name, content } of files) {
      const bytes = Uint8Array.from(atob(content), (c) => c.charCodeAt(0));
      data.items.add(new File([bytes], name));
    }
    return data;
  }, files);
  await target.dispatchEvent('dragover', { dataTransfer });
  if (end) await target.dispatchEvent('drop', { dataTransfer });
}

const notice = (person: Person, key: string, name: string) =>
  person.page.getByRole('group', { name: person.t(key).replace('{name}', name) });
const entry = (person: Person, name: string) =>
  person.page.locator('.nav').getByRole('button', { name, exact: true });

test('dropping books on a library, a catalogue or the main view', async ({ person }) => {
  const { page } = person;
  const [novels, comics] = [unique('Novels'), unique('Comics')];
  await person.createLibrary(novels);
  await person.createLibrary(comics);
  const main = page.locator('main');
  const text = { name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('notes') };

  // The library on screen, in each mode.
  const modes = ['grid', 'list', 'shelves', 'carousel'];
  for (const [i, mode] of modes.entries()) {
    await person.button(`view_${mode}`).click();
    await drop(page, main, [epub(`Drop ${i}`, 'A')]);
    await expect(page.locator('.page-head .sub')).toHaveText(new RegExp(`^${i + 1} `));
  }
  await person.button('view_grid').click();
  await expect(person.books).toHaveCount(4);

  // The target has a name. A file that cannot be added does not stop the others.
  await person.openSidebar();
  await drop(page, entry(person, novels), [epub('Emma', 'Jane Austen')], false);
  await expect(page.locator('.drop-hint')).toHaveText(
    person.t('drop_into').replace('{name}', novels),
  );
  await drop(page, entry(person, novels), [text, epub('Emma', 'Jane Austen')]);
  await expect(page.locator('.drop-hint')).toBeHidden();
  const result = notice(person, 'upload_to', novels);
  await expect(result.getByText(`${person.t('upload_ok')} · Emma`)).toBeVisible();
  await expect(result).toContainText(person.t('rejected_unsupported_format'));
  await result.getByRole('button', { name: person.t('close') }).click();
  await expect(result).toBeHidden();
  // The other library is still on screen.
  await expect(person.books).toHaveCount(4);

  // Several libraries: a card asks which one, and can be cancelled.
  await entry(person, person.t('all_libraries')).click();
  await expect(person.heading(person.t('all_libraries'))).toBeVisible();
  await expect(person.books).toHaveCount(5);
  await drop(page, main, [epub('Persuasion', 'Jane Austen')]);
  const card = person.dialog(person.t('drop_choose'));
  await card.getByRole('button', { name: person.t('cancel') }).click();
  await expect(card).toBeHidden();
  await drop(page, main, [epub('Persuasion', 'Jane Austen')]);
  await card.getByRole('button', { name: novels }).click();
  await expect(person.books).toHaveCount(6);

  // Beside a target, nothing happens and the page stays.
  await drop(page, page.locator('.footer'), [epub('Lost', 'A')]);
  await expect(person.books).toHaveCount(6);
  await expect(person.heading(person.t('all_libraries'))).toBeVisible();
});

test('books cannot be dropped where one can only read', async ({
  person,
  newPerson,
  newAccount,
}) => {
  const shared = unique('Shared');
  await person.createLibrary(shared);
  const account = await newAccount();
  await person.share(account.email, 'role_read');
  const reader = await newPerson();
  await reader.signIn(account);
  await expect(reader.heading(shared)).toBeVisible();
  let sent = 0;
  await reader.page.route('**/api/libraries/*/books', (route) => {
    if (route.request().method() === 'POST') sent += 1;
    return route.continue();
  });

  const main = reader.page.locator('main');
  const refused = reader.t('drop_refused').replace('{name}', shared);
  await drop(reader.page, main, [epub('Emma', 'Jane Austen')], false);
  await expect(reader.page.locator('.drop-hint')).toHaveText(refused);
  await drop(reader.page, main, [epub('Emma', 'Jane Austen')]);
  await expect(reader.page.getByRole('alert')).toContainText(refused);
  await expect(reader.dialog(reader.t('drop_choose'))).toBeHidden();

  // With a library of one's own, only that one is offered.
  const own = unique('Own');
  await reader.createLibrary(own);
  await reader.openSidebar();
  await entry(reader, reader.t('all_libraries')).click();
  await drop(reader.page, main, [epub('Emma', 'Jane Austen')]);
  const card = reader.dialog(reader.t('drop_choose'));
  await expect(card.getByRole('listitem')).toHaveText([own]);
  await card.getByRole('button', { name: own }).click();
  await expect(reader.books).toHaveCount(1);
  expect(sent).toBe(1);
});
