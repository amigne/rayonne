import { epub } from './books';
import { expect, test } from './fixtures';
import { KNOWN } from './server';

test('a new book is completed, checked and confirmed', async ({ person, page }) => {
  await person.createLibrary('Completed');
  await person.menu('manage', 'completion');
  const settings = person.dialog(person.t('completion'));
  const enabled = settings.getByLabel(person.t('completion_enabled'));
  await expect(enabled).not.toBeChecked();
  await enabled.click();
  await expect(enabled).toBeChecked();
  await page.keyboard.press('Escape');

  await person.addBooks(epub(KNOWN.title, KNOWN.author), epub('Nobody Knows', 'Bob'));
  // This happens in the background.
  const filter = page.getByRole('button', { name: `${person.t('to_check')} (2)` });
  await expect(async () => {
    await page.reload();
    await expect(filter).toBeVisible({ timeout: 2000 });
  }).toPass({ timeout: 60_000 });
  await expect(page.locator('.booklist .card .check')).toHaveCount(2);
  await filter.click();
  await expect(person.books).toHaveCount(2);

  const record = await person.open(KNOWN.title);
  await expect(record.getByText(person.t('check_reason_edition')).first()).toBeVisible();
  await expect(record.locator('.facts')).toContainText(KNOWN.publisher);
  const publisher = record.getByRole('group', { name: person.t('publisher'), exact: true });
  await publisher.getByLabel(person.t('check_other')).check();
  await publisher.getByRole('textbox').fill('Another Press');
  await record.getByRole('button', { name: person.t('check_confirm_next'), exact: true }).click();

  const next = person.dialog('Nobody Knows');
  await expect(next.getByText(person.t('check_reason_not_found'))).toBeVisible();
  await next.getByRole('button', { name: person.t('check_confirm'), exact: true }).click();
  await expect(next.getByText(person.t('check_reason_not_found'))).toBeHidden();
  await page.keyboard.press('Escape');
  await expect(page.getByText(person.t('no_match'))).toBeVisible();
  await page.getByRole('button', { name: person.t('clear_filters') }).click();
  await expect(person.books).toHaveCount(2);

  const again = await person.open(KNOWN.title);
  await expect(again.locator('.facts')).toContainText('Another Press');
  await again.getByText(person.t('origins')).click();
  await expect(again.locator('.origins')).toContainText('Bibliothèque nationale de France');
  await again.getByRole('button', { name: person.t('completion_undo'), exact: true }).click();
  await expect(
    again.getByRole('button', { name: person.t('completion_undo'), exact: true }),
  ).toBeHidden();
  // What someone wrote stays.
  await expect(again.locator('.facts')).toContainText('Another Press');
  expect(person.refused).toEqual([]);
});
