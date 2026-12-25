import { epub } from './books';
import { expect, test, unique } from './fixtures';

test('the carousel scrolls without a scroll bar', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Carousel'));
  await person.addBooks(epub('Alpha', 'A'), epub('Beta', 'B'), epub('Gamma', 'C'));
  await person.button('view_carousel').click();

  const covers = page.getByRole('listbox', { name: person.t('view_carousel') });
  const title = page.locator('.caption .title');
  await expect(title).toHaveText('Alpha');
  // Playwright hides all scroll bars, so their size would tell nothing.
  await expect(covers).toHaveCSS('scrollbar-width', 'none');

  await covers.press('ArrowRight');
  await expect(title).toHaveText('Beta');
  await covers.press('End');
  await expect(title).toHaveText('Gamma');
  await covers.press('Home');
  await expect(title).toHaveText('Alpha');
  await covers.evaluate((e) => e.scrollBy({ left: e.scrollWidth }));
  await expect(title).toHaveText('Gamma');
});
