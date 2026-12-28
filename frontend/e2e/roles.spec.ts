import { comic } from './books';
import { expect, test, unique } from './fixtures';

test('the people of a comic have their roles', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Comics'));
  const info = `<ComicInfo><Title>Nemo</Title><Series>Dreams</Series><Number>3</Number>
    <Writer>Ada Lovelace</Writer><Penciller>Bob Kane</Penciller>
    <Colorist>Cleo Smith</Colorist></ComicInfo>`;
  await person.addBooks(comic('nemo', 2, info));
  const volume = person
    .t('in_series__comic')
    .replace('{series}', 'Dreams')
    .replace('{number}', '3');
  await expect(page.locator('.booklist .card__authors')).toHaveText(
    `${volume} · Ada Lovelace, Bob Kane`,
  );

  const record = await person.open('Nemo');
  await expect(record.getByText(volume)).toBeVisible();
  const credit = (role: string) =>
    record.locator('.facts > div', {
      has: page.getByText(person.t(`role_${role}`), { exact: true }),
    });
  await expect(credit('writer')).toContainText('Ada Lovelace');
  await expect(credit('colorist')).toContainText('Cleo Smith');
  await expect(credit('letterer')).toHaveCount(0);

  await record.getByRole('button', { name: person.t('edit_metadata') }).click();
  const form = person.dialog(person.t('edit_metadata'));
  const list = (role: string) => form.getByLabel(person.t(`role_${role}`), { exact: true });
  await list('letterer').fill('Dan Brown');
  await list('letterer').press('Enter');
  // Not confirmed: saving does it.
  await list('none').fill('Eve Black');
  await form.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(form).toBeHidden();
  await expect(credit('letterer')).toContainText('Dan Brown');
  await expect(credit('none')).toContainText('Eve Black');
  await expect(record.locator('.authors')).toHaveText('Ada Lovelace, Bob Kane, Eve Black');
  await record.getByRole('button', { name: person.t('close') }).click();
  // It gives the focus back once it is gone, which would close the filter.
  await expect(record).toBeHidden();

  // The filter finds everyone.
  await person.menu('add_filter', 'column_author');
  const field = page.getByRole('combobox', { name: person.t('authors'), exact: true });
  await field.fill('Dan Brown');
  await field.press('Enter');
  await expect(page.getByRole('button', { name: `${person.t('remove')} Dan Brown` })).toBeVisible();
  await expect(person.books).toHaveText(['Nemo']);
});
