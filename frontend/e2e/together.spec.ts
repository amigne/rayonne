import { epub } from './books';
import { expect, test, unique } from './fixtures';

// Giving the same values to several books, then taking them back.
test('several books get a series, numbers and a tag, and lose them again', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Novels'));
  await person.addBooks(...['One', 'Two', 'Three'].map((title) => epub(title, 'Jane Austen')));
  await expect(person.books).toHaveCount(3);
  await person.button('view_list').click();
  const book = (title: string) => page.locator('[data-book]', { hasText: title });
  await book('One').focus();
  await page.keyboard.press('Control+a');
  await page.keyboard.press('Shift+F10');
  await page.getByRole('menuitem', { name: person.t('edit_metadata'), exact: true }).click();

  const dialog = person.dialog(person.t('edit_metadata'));
  const mode = (key: string) => dialog.getByRole('combobox', { name: person.t(key), exact: true });
  await expect(dialog.getByText('Jane Austen')).toBeVisible();
  await mode('series').selectOption('set');
  await dialog.locator('input[list="together-series"]').fill('Saga');
  await dialog.getByRole('checkbox', { name: person.t('edit_numbers') }).check();
  await mode('tags').selectOption('change');
  await dialog.getByLabel(person.t('edit_add')).fill('Classic');
  await dialog.getByRole('button', { name: person.t('edit_review') }).click();
  await expect(dialog.locator('dl')).toContainText('Saga');
  await expect(dialog.locator('dl')).toContainText('Classic');
  await dialog.locator('.actions .primary').click();
  await expect(dialog).toHaveCount(0);

  const notice = (key: string) =>
    page.locator('.notice', { hasText: person.t(key).split('{')[0] }).last();
  const undo = notice('edited_many').getByRole('button', { name: person.t('undo') });
  await expect(undo).toBeVisible();
  // By title: One, Three, Two.
  await page.keyboard.press('Escape');
  await book('Two').click();
  await expect(page.getByRole('dialog')).toContainText('Saga');
  await expect(page.getByRole('dialog')).toContainText('Classic');
  await expect(page.getByRole('dialog')).toContainText('3');
  await page.keyboard.press('Escape');
  await undo.click();
  await expect(notice('edit_undone')).toBeVisible();
  await book('Two').click();
  await expect(page.getByRole('dialog')).toContainText('Jane Austen');
  await expect(page.getByRole('dialog')).not.toContainText('Saga');
});
