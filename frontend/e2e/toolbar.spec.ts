import { epub } from './books';
import { expect, test, unique } from './fixtures';

test('all lists of the toolbar have the same arrow', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Arrows'));
  await person.addBooks(epub('Alpha', 'A'));

  // A long name is cut before the arrow.
  const views = page.getByRole('combobox', { name: person.t('views') });
  await views.selectOption('manage');
  const dialog = person.dialog(person.t('views'));
  await dialog.getByLabel(person.t('view_name')).fill('A view with quite a long name indeed');
  await dialog.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect(views.locator('option:checked')).toHaveText(/long name/);

  const sort = page.getByRole('combobox', { name: person.t('sort'), exact: true });
  const filter = page.locator('.chip', { has: person.button('reading_status') });
  const arrows = [filter.locator('svg'), sort.locator('+ svg'), views.locator('+ svg')];
  const lists = [filter, sort, views];
  const seen = [];
  for (const [i, arrow] of arrows.entries()) {
    const [a, list] = [(await arrow.boundingBox())!, (await lists[i].boundingBox())!];
    const path = await arrow.locator('path').getAttribute('d');
    const margin = Math.round(list.x + list.width - a.x - a.width);
    const middle = Math.round(a.y + a.height / 2 - list.y - list.height / 2);
    seen.push({ path, width: Math.round(a.width), margin, middle });
  }
  expect(seen[1]).toEqual(seen[0]);
  expect(seen[2]).toEqual(seen[0]);
  for (const list of [sort, views]) {
    await expect(list).toHaveCSS('appearance', 'none');
    const color = await list.evaluate((e) => getComputedStyle(e).color);
    await expect(list.locator('+ svg')).toHaveCSS('stroke', color);
  }

  await sort.selectOption({ label: person.t('sort_author') });
  await expect(sort).toHaveValue('author');
});

test('a filter opened while a record closes stays open', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Filters'));
  await person.addBooks(epub('Emma', 'Jane Austen'));
  const record = await person.open('Emma');
  await record.getByRole('button', { name: person.t('close') }).click();
  // The record is still sliding away.
  await person.button('reading_status').click();
  await expect(record).toBeHidden();
  await page.waitForTimeout(500);
  const choices = page.getByRole('group', { name: person.t('reading_status'), exact: true });
  await expect(choices).toBeVisible();
  await page.keyboard.press('Escape');

  // Otherwise the book has the focus again.
  await (await person.open('Emma')).getByRole('button', { name: person.t('close') }).click();
  await expect(record).toBeHidden();
  await expect(page.locator('[data-book]').first()).toBeFocused();
});
