import { epub } from './books';
import { expect, test, unique } from './fixtures';

test('a book shows its cover when it is taken off the shelf', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Shelves'));
  await person.addBooks(epub('Alpha', 'A'), epub('Beta', 'B'), epub('Gamma', 'C'));
  await person.button('view_shelves').click();
  const alpha = page.locator('.spine').filter({ hasText: 'Alpha' });
  const gamma = page.locator('.spine').filter({ hasText: 'Gamma' });
  const taken = page.locator('.taken');
  const front = taken.locator('.front');
  await expect(alpha).toBeVisible();
  // What is above the shelves comes later, and moves them.
  await expect(page.locator('#for-you')).toBeVisible();

  if (test.info().project.name === 'mobile') {
    await alpha.tap();
    await expect(person.dialog('Alpha')).toBeVisible();
    await expect(taken).toHaveCount(0);
    return;
  }

  const size = () =>
    page.evaluate(() => {
      const { scrollWidth, scrollHeight } = document.documentElement;
      return [scrollWidth, scrollHeight];
    });
  const [before, place] = [await size(), await gamma.boundingBox()];
  await alpha.hover();
  await expect(taken).toHaveCount(1);
  // Once it has turned, the cover has its whole width, in the window.
  const width = async () => Math.round((await front.boundingBox())?.width ?? 0);
  await expect.poll(width).toBe(176);
  await expect(front).toBeInViewport({ ratio: 1 });
  expect(await size()).toEqual(before);
  expect(await gamma.boundingBox()).toEqual(place);

  // The pointer moves over the cover: it stays.
  const box = (await taken.boundingBox())!;
  await page.mouse.move(box.x + box.width - 10, box.y + 30, { steps: 5 });
  await page.waitForTimeout(400);
  await expect(taken).toHaveCount(1);
  expect(await width()).toBe(176);

  // Only one at a time.
  await page.mouse.move(5, 5);
  await expect(taken).toHaveCount(0);
  await gamma.focus();
  await page.keyboard.press('Shift+Tab');
  await expect(taken).toContainText('Beta');
  await page.keyboard.press('Tab');
  await expect(taken).toContainText('Gamma');
  await expect(taken).toHaveCount(1);
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  await expect(taken).toHaveCount(0);

  await alpha.hover();
  await expect(taken).toHaveCount(1);
  await taken.click();
  await expect(person.dialog('Alpha')).toBeVisible();
});

test('a cover appears without moving for those who asked for it', async ({ person }) => {
  test.skip(test.info().project.name === 'mobile', 'needs a pointer');
  const { page } = person;
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await person.createLibrary(unique('Shelves'));
  await person.addBooks(epub('Alpha', 'A'));
  await person.button('view_shelves').click();
  await page.locator('.spine').hover();
  await expect(page.locator('.taken')).toHaveCount(1);
  expect(Math.round((await page.locator('.front').boundingBox())!.width)).toBe(176);
  await page.mouse.move(5, 5);
  await expect(page.locator('.taken')).toHaveCount(0);
});
