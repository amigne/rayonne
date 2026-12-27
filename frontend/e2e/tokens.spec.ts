import { epub } from './books';
import { expect, test, unique } from './fixtures';

test('a program only does what its token allows', async ({ page, person, request }) => {
  const [seen, hidden] = [unique('Seen'), unique('Hidden')];
  await person.createLibrary(hidden);
  await person.createLibrary(seen);
  await person.addBooks(epub('Novel', 'A. Author'));
  await expect(person.books.filter({ hasText: 'Novel' })).toBeVisible();

  await person.menu('account', 'preferences');
  const dialog = person.dialog(person.t('preferences'));
  const box = (name: string) => dialog.getByRole('checkbox', { name });
  await dialog.getByLabel(person.t('token_name')).fill('Script');
  const use = dialog.getByLabel(person.t('token_preset'), { exact: true });
  await expect(use).toHaveValue('reader');
  await expect(box(person.t('token_right_delete'))).not.toBeChecked();
  await use.selectOption('read');
  await expect(box(person.t('token_right_download'))).not.toBeChecked();
  await box(person.t('token_right_edit')).check();
  await expect(use).toHaveValue('own');
  await box(person.t('token_all_libraries')).uncheck();
  const create = dialog.getByRole('button', { name: person.t('token_create'), exact: true });
  await expect(create).toBeDisabled();
  await box(seen).check();
  await dialog.getByLabel(person.t('token_end'), { exact: true }).selectOption('30');
  await create.click();

  const token = await dialog.getByText(/^rayonne_/).innerText();
  const send = (method: string, path: string, data?: object) =>
    request.fetch(`/api${path}`, {
      method,
      data,
      headers: { authorization: `Bearer ${token}` },
    });
  const { libraries } = await (await send('GET', '/libraries')).json();
  expect(libraries.map((library: { name: string }) => library.name)).toEqual([seen]);
  const { books } = await (await send('GET', '/books')).json();
  const book = `/books/${books[0].id}`;
  expect((await send('PATCH', book, { title: 'Novel, corrected' })).status()).toBe(200);
  expect((await send('GET', `${book}/formats/EPUB`)).status()).toBe(403);

  // Reduced, it does not edit any more.
  const known = dialog.getByRole('listitem').filter({ hasText: 'Script' });
  await expect(known).toContainText(seen);
  await known.getByRole('button', { name: `${person.t('token_reduce')} Script` }).click();
  await known.getByRole('checkbox', { name: person.t('token_right_edit') }).uncheck();
  await known.getByRole('button', { name: person.t('save') }).click();
  await expect(known.getByRole('checkbox')).toHaveCount(0);
  await expect(known).not.toContainText(person.t('token_right_edit'));
  expect((await send('PATCH', book, { title: 'Again' })).status()).toBe(403);
  expect((await send('GET', book)).status()).toBe(200);

  await known.getByRole('button', { name: `${person.t('token_revoke')} Script` }).click();
  await known.getByRole('button', { name: person.t('token_revoke_confirm') }).click();
  await expect(known.getByRole('button')).toHaveCount(0);
  expect((await send('GET', book)).status()).toBe(401);
  await page.keyboard.press('Escape');
});
