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
  await mode('published').selectOption('set');
  await dialog.getByLabel(person.t('date_kind')).selectOption('year');
  await dialog.getByLabel(person.t('year'), { exact: true }).fill('1813');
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
  await expect(page.getByRole('dialog')).toContainText('1813');
  await page.keyboard.press('Escape');
  await undo.click();
  await expect(notice('edit_undone')).toBeVisible();
  await book('Two').click();
  await expect(page.getByRole('dialog')).toContainText('Jane Austen');
  await expect(page.getByRole('dialog')).not.toContainText('Saga');
  await expect(page.getByRole('dialog')).not.toContainText('1813');
});

test('the date of a book says only what is known', async ({ person, language }) => {
  const { page } = person;
  await person.createLibrary(unique('Dates'));
  await person.addBooks(epub('Emma', 'Jane Austen'));
  const day = language === 'fr' ? '4 mars 1971' : 'March 4, 1971';
  const month = language === 'fr' ? 'mars 1971' : 'March 1971';
  for (const [kind, fill, shown] of [
    ['day', { date_day: '1971-03-04' }, day],
    ['month', {}, month],
    ['year', {}, '1971'],
    ['unknown', {}, null],
  ] as const) {
    let record = await person.open('Emma');
    await record.getByRole('button', { name: person.t('edit_metadata'), exact: true }).click();
    const form = person.dialog(person.t('edit_metadata'));
    await form.getByLabel(person.t('date_kind')).selectOption(kind);
    for (const [name, value] of Object.entries(fill)) {
      await form.getByLabel(person.t(name), { exact: true }).fill(value);
    }
    await form.getByRole('button', { name: person.t('save'), exact: true }).click();
    await expect(form).toBeHidden();
    await page.reload();
    record = page.getByRole('dialog');
    if (!(await record.isVisible())) record = await person.open('Emma');
    const published = record.locator('.facts dt', { hasText: person.t('published') });
    if (shown) await expect(published.locator('xpath=following-sibling::dd')).toHaveText(shown);
    else await expect(published).toHaveCount(0);
    await record
      .getByRole('button', { name: person.t('close') })
      .first()
      .click();
    await expect(record).toBeHidden();
  }
});
