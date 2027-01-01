import { epub } from './books';
import { expect, test, unique } from './fixtures';

test('looking for a book in the bookshops', async ({ person }) => {
  const { page } = person;
  const context = page.context();
  const asked: { url: string; referer?: string }[] = [];
  await context.route(/^https?:\/\/(www\.)?(amazon|kobo)\./, async (route) => {
    asked.push({
      url: route.request().url(),
      referer: (await route.request().headerValue('referer')) ?? undefined,
    });
    await route.fulfill({ contentType: 'text/html', body: '<h1>Shop</h1>' });
  });
  await person.createLibrary(unique('Novels'));
  await person.addBooks(epub('Émile', 'Jane Austen'));
  const record = await person.open('Émile');

  // With the keyboard only.
  const button = record.getByRole('button', { name: person.t('find_on') });
  await button.focus();
  await page.keyboard.press('Enter');
  const links = record.getByRole('menuitem');
  await expect(links).toHaveCount(4);
  await expect(links.first()).toBeFocused();
  await expect(record.getByRole('menu')).toBeInViewport({ ratio: 1 });
  await page.keyboard.press('Escape');
  await expect(links).toHaveCount(0);
  await expect(button).toBeFocused();

  // Nothing was asked until a link is followed.
  expect(asked).toEqual([]);
  await button.click();
  const shop = context.waitForEvent('page');
  await links.filter({ hasText: 'Kobo' }).click();
  await expect((await shop).getByRole('heading', { name: 'Shop' })).toBeVisible();
  expect(asked).toEqual([
    {
      url: 'https://www.kobo.com/search?query=%C3%89mile%20Jane%20Austen',
      referer: undefined,
    },
  ]);
  await expect(record).toBeVisible();
});
