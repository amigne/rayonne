import { epub } from './books';
import { expect, test, unique } from './fixtures';

test('choosing the languages of a document', async ({ person, language }) => {
  const { page } = person;
  await person.createLibrary(unique('Languages'));
  await person.addBooks(epub('Dracula', 'Bram Stoker'), epub('Emma', 'Jane Austen'));
  const names = { fr: ['anglais', 'français'], en: ['English', 'French'] }[language];

  const record = await person.open('Dracula');
  await record.getByRole('button', { name: person.t('edit_metadata') }).click();
  const form = person.dialog(person.t('edit_metadata'));
  const field = form.locator('.field', {
    has: page.getByText(person.t('languages'), { exact: true }),
  });
  const input = form.getByLabel(person.t('languages'), { exact: true });
  for (const written of ['English', 'fr', 'Francais']) {
    await input.fill(written);
    await input.press('Enter');
    await expect(input).toHaveValue('');
  }
  const chosen = field.getByRole('listitem');
  await expect(chosen).toHaveCount(2);
  for (const [n, name] of names.entries()) await expect(chosen.nth(n)).toContainText(name);

  const save = form.getByRole('button', { name: person.t('save'), exact: true });
  await input.fill('qwertzuiop');
  await save.click();
  await expect(field.getByRole('alert')).toHaveText(person.t('language_refused'));
  await expect(form).toBeVisible();
  await input.fill('');
  await save.click();
  await expect(form).toBeHidden();
  await expect(record.getByText(names.join(', '))).toBeVisible();
  await record.getByRole('button', { name: person.t('close') }).click();
  await expect(record).toBeHidden();

  await person.button('column_language').click();
  const choices = page.getByRole('group', { name: person.t('column_language'), exact: true });
  await expect(choices.getByRole('checkbox', { name: names[1], exact: true })).toHaveCount(1);
  await choices.getByRole('checkbox', { name: names[1], exact: true }).check();
  await expect(person.books).toHaveText(['Dracula']);
});
