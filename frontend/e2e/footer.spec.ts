import type { Locator, Page } from '@playwright/test';
import { comic, epub } from './books';
import { administrator, expect, Person, test, unique } from './fixtures';

/** The footer is at the bottom of the window, on one line, from edge to edge. */
async function atBottom(page: Page): Promise<void> {
  const { width, height } = page.viewportSize()!;
  await expect
    .poll(async () => {
      const box = (await page.locator('.footer').boundingBox())!;
      return [box.x, Math.round(box.y + box.height), Math.round(box.width), box.height < 40];
    })
    .toEqual([0, height, width, true]);
}

const toEnd = (page: Page) => page.evaluate(() => scrollTo(0, document.body.scrollHeight));

/** The end of an element is not behind the footer, once the page is at its own end. */
async function above(page: Page, element: Locator): Promise<void> {
  const footer = (await page.locator('.footer').boundingBox())!;
  await expect
    .poll(async () => {
      // Again each time: what is still loading makes the page longer.
      await toEnd(page);
      const box = (await element.boundingBox())!;
      return Math.round(box.y + box.height - footer.y);
    })
    .toBeLessThanOrEqual(0);
}

test('the footer gives the licences of what others wrote', async ({ person }) => {
  const link = person.page.locator('.footer__notices');
  await expect(link).toBeInViewport({ ratio: 1 });
  const answer = await person.page.request.get((await link.getAttribute('href'))!);
  expect(answer.headers()['content-type']).toContain('text/plain');
  const text = await answer.text();
  for (const name of ['svelte', 'pdfjs-dist', 'epubjs']) expect(text).toContain(`\n${name} `);
});

test('the footer stays at the bottom of the main view', async ({ person }) => {
  const { page } = person;
  await atBottom(page);
  await person.createLibrary(unique('Footer'));
  await person.addBooks(...Array.from({ length: 12 }, (_, i) => epub(`Book ${i + 10}`, 'A')));

  for (const mode of ['grid', 'list', 'shelves', 'carousel']) {
    await person.button(`view_${mode}`).click();
    await atBottom(page);
    await toEnd(page);
    await atBottom(page);
    await page.evaluate(() => scrollTo(0, 0));
  }
  await person.button('view_grid').click();
  await expect(person.books).not.toHaveCount(0);
  await toEnd(page);
  await above(page, person.books.last());

  await person.openSidebar();
  await above(page, page.locator('.sidebar'));
  await atBottom(page);
  if (await page.locator('.nav-scrim').isVisible()) {
    await page.mouse.click(page.viewportSize()!.width - 5, 300);
  } else {
    await page.locator('.rail-btn').click();
    await atBottom(page);
  }

  await page.evaluate(() => scrollTo(0, 0));
  const record = await person.open('Book 10');
  await above(page, record);
  await atBottom(page);
  await record.getByRole('button', { name: person.t('edit_metadata') }).click();
  const dialog = person.dialog(person.t('edit_metadata'));
  await expect(dialog).toBeVisible();
  const { width, height } = page.viewportSize()!;
  const top = await page.evaluate(
    ([x, y]) => document.elementFromPoint(x, y)?.closest('.footer') === null,
    [width / 2, height - 5],
  );
  expect(top).toBe(true);
});

test('the footer stays at the bottom of the other screens', async ({ page, language }) => {
  const person = new Person(page, language);
  await page.goto('/');
  await atBottom(page);
  await person.signIn(administrator());
  await person.administer('audit');
  await expect(page.getByRole('tabpanel').locator('li').first()).toBeVisible();
  await atBottom(page);
  await toEnd(page);
  await atBottom(page);
  await above(page, page.locator('.admin'));
  await page.getByRole('button', { name: `← ${person.t('back')}` }).click();

  await person.createLibrary(unique('Footer'));
  await person.addBooks(comic('Pages'));
  const record = await person.open('Pages');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  await expect(page.getByRole('img', { name: 'Page 1' })).toBeVisible();
  await atBottom(page);
  // The reader fits in the window: there is nothing to scroll.
  await above(page, page.locator('.reader'));
  const extra = () =>
    page.evaluate(
      () => document.documentElement.scrollHeight - document.documentElement.clientHeight,
    );
  expect(await extra()).toBe(0);
});
