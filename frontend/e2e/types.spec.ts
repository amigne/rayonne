import { comic, epub, pdf } from './books';
import { expect, test, unique } from './fixtures';

test('giving types to documents, then finding them by type', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Kiosk'));
  await person.addBooks(epub('Dracula', 'Bram Stoker'), pdf('Weekly'), pdf('Daily'));
  await expect(page.getByRole('status').first()).toHaveText(`3 ${person.t('books_other__book')}`);
  // Nothing to choose from yet.
  await expect(person.button('type')).toHaveCount(0);
  await person.addBooks(comic('Nemo'));
  await expect(page.getByRole('status').first()).toHaveText(`4 ${person.t('books_other')}`);
  const card = (title: string) => page.locator('.booklist .card', { hasText: title });
  await expect(card('Nemo')).toContainText(person.t('type_comic'));

  // One.
  const record = await person.open('Weekly');
  await record.getByRole('button', { name: person.t('edit_metadata') }).click();
  const form = person.dialog(person.t('edit_metadata'));
  await form.getByLabel(person.t('type'), { exact: true }).selectOption('magazine');
  await expect(form.getByLabel(person.t('series__magazine'), { exact: true })).toBeVisible();
  await form.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(form).toBeHidden();
  await expect(record.getByText(person.t('type_magazine'), { exact: true })).toBeVisible();
  await record.getByRole('button', { name: person.t('close') }).click();
  await expect(card('Weekly')).toContainText(person.t('type_magazine'));

  // Those chosen.
  await person.menu('manage', 'select_books');
  await person.books.filter({ hasText: 'Daily' }).click();
  await page
    .locator('.count')
    .getByRole('button', { name: person.t('change_type') })
    .click();
  const change = person.dialog(person.t('change_type'));
  await expect(change.locator('strong')).toHaveText(`1 ${person.t('books_one')}`);
  await change.getByRole('radio', { name: person.t('type_newspaper') }).check();
  await change.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(change).toBeHidden();
  await expect(card('Daily')).toContainText(person.t('type_newspaper'));

  // Both together, then one of them.
  await person.button('type').click();
  const choices = page.getByRole('group', { name: person.t('type'), exact: true });
  await choices.getByLabel(person.t('types_periodical'), { exact: true }).check();
  await expect(person.books).toHaveText(['Daily', 'Weekly']);
  await choices.getByLabel(person.t('types_newspaper'), { exact: true }).uncheck();
  await expect(person.books).toHaveText(['Weekly']);
  await expect(page.getByRole('status').first()).toHaveText(`1 ${person.t('books_one__magazine')}`);
  await page.keyboard.press('Escape');
  await person.button('clear_filters').click();
  await expect(person.books).toHaveCount(4);
});
