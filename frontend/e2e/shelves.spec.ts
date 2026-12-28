import { comic, epub } from './books';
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

test('the next book comes even if the browser does not tell the end of an animation', async ({
  person,
}) => {
  test.skip(test.info().project.name === 'mobile', 'needs a keyboard');
  const { page } = person;
  await page.addInitScript(() => {
    Object.defineProperty(Animation.prototype, 'finished', { get: () => new Promise(() => {}) });
  });
  await page.reload();
  await person.createLibrary(unique('Shelves'));
  await person.addBooks(epub('Alpha', 'A'), epub('Beta', 'B'));
  await person.button('view_shelves').click();
  await expect(page.locator('#for-you')).toBeVisible();
  const taken = page.locator('.taken');
  await page.locator('.spine').filter({ hasText: 'Alpha' }).focus();
  await page.keyboard.press('Tab');
  await expect(taken).toContainText('Beta');
  // Once it has moved: before, it does not need to go back.
  await page.waitForTimeout(300);
  await page.keyboard.press('Shift+Tab');
  await expect(taken).toContainText('Alpha');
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

  /** Follows the book frame by frame, from this event of the page, which `leave` causes. */
  const follow = async (event: string, leave: () => Promise<unknown>): Promise<WayBack> => {
    // The page has to listen before anything happens.
    const way = await page.evaluateHandle((event) => {
      const result = new Promise<WayBack>((resolve) => {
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
      });
      // In an object, so that nobody waits for it yet.
      return { result };
    }, event);
    await leave();
    return way.evaluate(({ result }) => result);
  };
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
  check(await follow('pointerout', () => page.mouse.move(5, 5)));

  await page.locator('.spine').filter({ hasText: 'Alpha' }).focus();
  await page.keyboard.press('Tab');
  await expect(taken).toContainText('Beta');
  await expect.poll(width).toBe(176);
  await page.waitForTimeout(300);
  const blur = () => page.evaluate(() => (document.activeElement as HTMLElement).blur());
  check(await follow('focusout', blur));
});

test('a book comes off its shelf with its cover', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Shelves'));
  await person.addBooks(comic('Alpha', 1), comic('Beta', 2), comic('Gamma', 3), epub('Zeta', 'Z'));
  await expect(person.books).toHaveCount(4);

  // Covers wait here until they are let through.
  let held: (() => void)[] = [];
  let holding = false;
  const asked: string[] = [];
  await page.route('**/books/*/cover', async (route) => {
    asked.push(route.request().url());
    if (holding) await new Promise<void>((resolve) => held.push(resolve));
    await route.continue().catch(() => undefined);
  });
  const letThrough = () => {
    for (const go of held) go();
    held = [];
  };
  const show = async () => {
    // The page that goes away may still ask for some.
    await page.reload({ waitUntil: 'commit' });
    asked.length = 0;
    await expect(page.locator('#for-you')).toBeVisible();
    await expect(page.locator('.spine')).toHaveCount(4);
  };
  const spine = (title: string) => page.locator('.spine').filter({ hasText: title });
  const taken = page.locator('.taken');
  const image = taken.locator('.front img');
  // The next page would otherwise ask for the display before it is saved.
  const saved = page.waitForResponse(
    (r) => r.url().endsWith('/me/display') && r.request().method() === 'PUT',
  );
  await person.button('view_shelves').click();
  await saved;
  await expect(page.locator('.spine')).toHaveCount(4);

  if (test.info().project.name === 'mobile') {
    await show();
    await page.waitForTimeout(1000);
    expect(asked).toEqual([]);
    return;
  }

  // They are all there before the pointer comes, and only once.
  await show();
  await expect.poll(() => asked.length).toBe(3);
  await page.waitForTimeout(500);
  const withCover = page.evaluate(
    () =>
      new Promise<boolean>((resolve) => {
        const watch = () => {
          const front = document.querySelector('.taken .front');
          if (!front) return void requestAnimationFrame(watch);
          const cover = front.querySelector('img');
          resolve(!!cover?.complete && cover.naturalWidth > 0);
        };
        watch();
      }),
  );
  await spine('Alpha').hover();
  // From the first moment.
  expect(await withCover).toBe(true);
  await page.mouse.move(5, 5);
  await expect(taken).toHaveCount(0);
  await spine('Alpha').hover();
  await expect(image).toBeVisible();
  expect(asked).toHaveLength(3);

  // Without a cover, a book does not wait.
  holding = true;
  await show();
  await spine('Zeta').hover();
  await expect(taken).toHaveCount(1, { timeout: 900 });
  await page.mouse.move(5, 5);
  await expect(taken).toHaveCount(0);

  // It stays on its shelf until its cover comes, or for good if the pointer leaves.
  await spine('Beta').hover();
  await page.waitForTimeout(400);
  await expect(taken).toHaveCount(0);
  await page.mouse.move(5, 5);
  await page.waitForTimeout(1300);
  await expect(taken).toHaveCount(0);
  await spine('Beta').hover();
  await page.waitForTimeout(300);
  await expect(taken).toHaveCount(0);
  letThrough();
  await expect(image).toBeVisible();
  await page.mouse.move(5, 5);
  await expect(taken).toHaveCount(0);

  // After a while, it comes all the same, and its cover later.
  await show();
  await spine('Gamma').hover();
  await expect(taken).toHaveCount(1);
  await expect(image).toHaveCount(0);
  letThrough();
  await expect(image).toBeVisible();
  await taken.click();
  await expect(person.dialog('Gamma')).toBeVisible();
  letThrough();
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
