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

test('the carousel goes on when it is thrown with the mouse', async ({ person }) => {
  test.skip(test.info().project.name === 'mobile', 'needs a mouse');
  const { page } = person;
  const last = 24;
  await person.createLibrary(unique('Carousel'));
  const names = Array.from({ length: last + 1 }, (_, i) => `Book ${String(i).padStart(2, '0')}`);
  await person.addBooks(...names.map((name) => epub(name, 'A', 1)));
  await person.button('view_carousel').click();

  const covers = page.getByRole('listbox', { name: person.t('view_carousel') });
  await expect(page.locator('.caption .title')).toHaveText('Book 00');
  const left = () => covers.evaluate((e) => e.scrollLeft);
  const end = await covers.evaluate((e) => e.scrollWidth - e.clientWidth);
  const step = end / last;
  /** Waits until it no longer moves, then gives the cover that is in the middle. */
  const stopped = async () => {
    await expect
      .poll(async () => {
        const before = await left();
        await page.waitForTimeout(300);
        return (await left()) - before;
      })
      .toBe(0);
    const index = (await left()) / step;
    expect(Math.abs(index - Math.round(index))).toBeLessThan(0.02);
    return Math.round(index);
  };
  const box = (await covers.boundingBox())!;
  const y = box.y + box.height / 2;
  const browser = await page.context().newCDPSession(page);
  /**
   * Pulls the covers by 150 pixels to the left, and lets them go at full speed. The times
   * are given: those of `page.mouse` depend on how fast the machine draws.
   */
  const throwIt = async () => {
    const middle = box.x + box.width / 2;
    await page.mouse.move(middle - 75, y);
    const start = Date.now() - 80;
    const send = (type: string, x: number, after: number, buttons: number) =>
      browser.send('Input.dispatchMouseEvent', {
        type: type as 'mouseMoved',
        x,
        y,
        button: 'left',
        buttons,
        clickCount: type === 'mouseMoved' ? 0 : 1,
        timestamp: (start + after) / 1000,
      });
    await send('mousePressed', middle + 75, 0, 1);
    for (let i = 1; i <= 6; i++) await send('mouseMoved', middle + 75 - 25 * i, 10 * i, 1);
    await send('mouseReleased', middle - 75, 70, 0);
  };

  await expect(async () => {
    await covers.press('Home');
    expect(await stopped()).toBe(0);
    await throwIt();
    expect(await stopped()).toBeGreaterThan(Math.round(150 / step));
  }).toPass();
  await expect(page.getByRole('dialog')).toHaveCount(0);

  // A press catches it, and is not a click.
  await expect(async () => {
    await page.mouse.up();
    await covers.press('Home');
    expect(await stopped()).toBe(0);
    await throwIt();
    await page.mouse.down();
    const caught = await left();
    await page.waitForTimeout(300);
    expect(await left()).toBe(caught);
    await page.mouse.up();
    expect(await stopped()).toBe(Math.round(caught / step));
  }).toPass();
  await expect(page.getByRole('dialog')).toHaveCount(0);

  // Without inertia, it goes to the nearest cover. The choice is kept.
  await person.button('inertia').click();
  const saved = page.waitForResponse(
    (answer) => answer.url().endsWith('/me/display') && answer.request().method() === 'PUT',
  );
  await page.getByRole('slider', { name: person.t('inertia') }).fill('0');
  await saved;
  await page.reload();
  await covers.press('Home');
  expect(await stopped()).toBe(0);
  await throwIt();
  expect(await stopped()).toBe(Math.round(150 / step));

  // A press catches it on the way there too.
  await covers.press('Home');
  expect(await stopped()).toBe(0);
  await throwIt();
  await page.mouse.down();
  const caught = await left();
  await page.waitForTimeout(300);
  expect(await left()).toBe(caught);
  await page.mouse.up();
  expect(await stopped()).toBe(Math.round(caught / step));
  await expect(page.getByRole('dialog')).toHaveCount(0);
});

test('the carousel does not go on for those who asked for less motion', async ({ person }) => {
  test.skip(test.info().project.name === 'mobile', 'needs a mouse');
  const { page } = person;
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await person.createLibrary(unique('Carousel'));
  await person.addBooks(...['A', 'B', 'C', 'D', 'E', 'F', 'G'].map((name) => epub(name, 'A', 1)));
  await person.button('view_carousel').click();
  const covers = page.getByRole('listbox', { name: person.t('view_carousel') });
  await expect(page.locator('.caption .title')).toHaveText('A');
  const box = (await covers.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2 + 60, box.y + 80);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width / 2 - 60, box.y + 80, { steps: 4 });
  await page.mouse.up();
  const near = await covers.evaluate((e) => e.scrollLeft);
  await page.waitForTimeout(400);
  expect(await covers.evaluate((e) => e.scrollLeft)).toBe(near);
});

test('the carousel does not go back when the browser reports scrolling late', async ({
  person,
}) => {
  const { page } = person;
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await person.createLibrary(unique('Carousel'));
  await person.addBooks(...['A', 'B', 'C', 'D', 'E'].map((name) => epub(name, 'A', 1)));
  await person.button('view_carousel').click();
  const covers = page.getByRole('listbox', { name: person.t('view_carousel') });
  const title = page.locator('.caption .title');
  await expect(title).toHaveText('A');

  // Half a second late, as WebKit can be on a busy machine.
  await page.evaluate(() => {
    const late = (e: Event) => {
      if (!e.isTrusted) return;
      e.stopImmediatePropagation();
      const { target } = e;
      setTimeout(() => target?.dispatchEvent(new Event('scroll')), 500);
    };
    window.addEventListener('scroll', late, { capture: true });
  });
  const left = () => covers.evaluate((e) => e.scrollLeft);
  await covers.press('End');
  const end = await left();
  expect(end).toBeGreaterThan(0);
  await page.waitForTimeout(1200);
  expect(await left()).toBe(end);
  await expect(title).toHaveText('E');
  await person.button('prev').click();
  await expect(title).toHaveText('D');
  await page.waitForTimeout(700);
  await expect(title).toHaveText('D');
});

test('the carousel goes where it is scrolled, even on its way to a cover', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Carousel'));
  await person.addBooks(...['A', 'B', 'C', 'D', 'E'].map((name) => epub(name, 'A', 1)));
  await person.button('view_carousel').click();
  const covers = page.getByRole('listbox', { name: person.t('view_carousel') });
  const title = page.locator('.caption .title');
  await expect(title).toHaveText('A');
  await covers.press('End');
  await expect(title).toHaveText('E');
  await covers.press('Home');
  // As soon as it is almost there.
  await covers.evaluate(
    (e) =>
      new Promise<void>((done) => {
        const watch = () => {
          if (e.scrollLeft > 20) return;
          e.removeEventListener('scroll', watch);
          e.scrollTo({ left: e.scrollWidth, behavior: 'instant' });
          done();
        };
        e.addEventListener('scroll', watch);
      }),
  );
  await page.waitForTimeout(600);
  await expect(title).toHaveText('E');
});
