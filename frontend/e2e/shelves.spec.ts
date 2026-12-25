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

/** What is seen of a book until it is gone, from the moment it is put back. */
interface WayBack {
  /** In milliseconds. */
  lasted: number;
  /** Widths of the cover, that goes down to nothing when the spine is in front. */
  covers: number[];
  /** Whether the place on the shelf was empty all along. */
  empty: boolean;
}

test('a book goes back to its shelf the way it came out', async ({ person }) => {
  test.skip(test.info().project.name === 'mobile', 'needs a pointer');
  const { page } = person;
  await person.createLibrary(unique('Shelves'));
  await person.addBooks(epub('Alpha', 'A'), epub('Beta', 'B'));
  await person.button('view_shelves').click();
  await expect(page.locator('#for-you')).toBeVisible();
  const taken = page.locator('.taken');
  const width = async () => Math.round((await taken.locator('.front').boundingBox())?.width ?? 0);

  /** Follows the book frame by frame, once `leave` is dispatched to the page. */
  const follow = (event: string) =>
    page.evaluate(
      (event) =>
        new Promise<WayBack>((resolve) => {
          const covers: number[] = [];
          let empty = true;
          const watch = (start: number) => {
            const front = document.querySelector('.taken .front');
            if (!front) {
              resolve({ lasted: performance.now() - start, covers, empty });
              return;
            }
            covers.push(front.getBoundingClientRect().width);
            empty &&= !!document.querySelector('.spine.out');
            requestAnimationFrame(() => watch(start));
          };
          document.addEventListener(event, () => watch(performance.now()), {
            once: true,
            capture: true,
          });
        }),
      event,
    );
  const check = ({ lasted, covers, empty }: WayBack) => {
    // As long as the way out, except for a frame or two.
    expect(lasted).toBeGreaterThan(440);
    expect(empty).toBe(true);
    // It starts from its cover, that is then seen from the side.
    expect(covers[0]).toBeGreaterThan(170);
    expect(covers.some((width) => width > 5 && width < 165)).toBe(true);
    // It never turns the other way.
    for (const [i, width] of covers.entries()) {
      if (i) expect(width).toBeLessThan(covers[i - 1] + 12);
    }
  };

  await page.locator('.spine').filter({ hasText: 'Alpha' }).hover();
  await expect.poll(width).toBe(176);
  // Completely out, and still for a while.
  await page.waitForTimeout(300);
  const left = follow('pointerout');
  await page.mouse.move(5, 5);
  check(await left);

  await page.locator('.spine').filter({ hasText: 'Alpha' }).focus();
  await page.keyboard.press('Tab');
  await expect(taken).toContainText('Beta');
  await expect.poll(width).toBe(176);
  await page.waitForTimeout(300);
  const blurred = follow('focusout');
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  check(await blurred);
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
