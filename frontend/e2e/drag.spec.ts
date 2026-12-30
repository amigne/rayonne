import type { Locator } from '@playwright/test';
import { comic, epub } from './books';
import { drop } from './drag';
import { expect, test, unique, type Person } from './fixtures';

// Browsers drag images by themselves, unlike the covers that are made from a title.
const entry = (person: Person, name: string) =>
  person.page.locator('.nav').getByRole('button', { name, exact: true });

/** Presses the mouse in the middle of an image, and moves it a little. */
async function pull(person: Person, image: Locator): Promise<void> {
  const { mouse } = person.page;
  const box = (await image.boundingBox())!;
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  await mouse.move(x, y);
  await mouse.down();
  await mouse.move(x + 24, y + 12, { steps: 4 });
}

/** The books of the library on screen. */
const count = (person: Person, books: number) =>
  expect
    .poll(async () => parseInt(await person.page.locator('.page-head .sub').innerText()))
    .toBe(books);

test.beforeEach(({ page }) => {
  test.skip(page.viewportSize()!.width < 800, 'needs a mouse, and the libraries on screen');
});

test('files can be dropped after a book with a cover was dragged', async ({ person }) => {
  const { page } = person;
  const [novels, comics] = [unique('Novels'), unique('Comics')];
  await person.createLibrary(novels);
  await person.createLibrary(comics);
  // The first one, whatever is added after it.
  await person.addBooks(comic('Album'));
  await count(person, 1);
  const main = page.locator('main');
  let books = 1;

  // Released where it was, in each mode.
  for (const mode of ['grid', 'list', 'shelves', 'carousel']) {
    await person.button(`view_${mode}`).click();
    // On a shelf, the cover comes with the mouse.
    if (mode === 'shelves') await page.locator('.spine').first().hover();
    const cover = page.locator(mode === 'carousel' ? '.turning img.cover' : '[data-carry] img');
    await expect(cover).toBeVisible();
    await pull(person, cover);
    await page.mouse.up();
    await drop(page, main, [epub(`Drop ${books}`, 'A')], false);
    await expect(page.locator('.drop-hint')).toHaveText(
      person.t('drop_into').replace('{name}', comics),
    );
    await drop(page, main, [epub(`Drop ${books}`, 'A')]);
    await count(person, ++books);
  }

  // Dropped on another library.
  await person.button('view_grid').click();
  const cover = page.locator('.booklist img.cover');
  await expect(cover).toBeVisible();
  await pull(person, cover);
  const to = (await entry(person, novels).boundingBox())!;
  await page.mouse.move(to.x + 30, to.y + to.height / 2, { steps: 5 });
  await page.mouse.up();
  await count(person, books - 1);
  await drop(page, entry(person, novels), [epub('Emma', 'Jane Austen')]);
  await entry(person, novels).click();
  await expect(person.heading(novels)).toBeVisible();
  await count(person, 2);
  await expect(cover).toBeVisible();

  // On the record of a book, and in the dialog that adds books.
  await pull(person, cover);
  await page.mouse.up();
  await person.books.filter({ hasText: 'Emma' }).evaluate((e: HTMLElement) => e.click());
  const record = person.dialog('Emma');
  await expect(record.locator('.hero')).toBeVisible();
  await drop(page, record.locator('.hero'), [comic('Emma', 2)]);
  await expect(record.locator('.files .file')).toHaveText(['CBZ', 'EPUB']);
  await record.getByRole('button', { name: person.t('close') }).click();
  await pull(person, cover.first());
  await page.mouse.up();
  await person.addBook.evaluate((e: HTMLElement) => e.click());
  const dialog = person.dialog(person.t('add_book'));
  await drop(page, dialog.locator('.dropzone'), [epub('Persuasion', 'Jane Austen')]);
  await expect(dialog.getByText(person.t('upload_ok'))).toBeVisible();
});

test('an image of the page is not a file to add', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Comics'));
  await person.addBooks(comic('Nemo'));
  const main = page.locator('main');
  const record = await person.open('Nemo');
  const cover = record.locator('.hero img').first();
  await expect(cover).toBeVisible();
  let sent = 0;
  page.on('request', (request) => {
    if (request.method() === 'POST' && request.url().endsWith('/books')) sent += 1;
  });

  // Nor on its own record.
  const place = (await main.boundingBox())!;
  await pull(person, cover);
  await page.mouse.move(place.x + 60, place.y + 200, { steps: 5 });
  await expect(page.locator('.drop-hint')).toBeHidden();
  await page.mouse.up();
  expect(sent).toBe(0);

  // The image leaves the page during the drag: nothing tells that it is over.
  await pull(person, cover);
  await cover.evaluate((e) => e.remove());
  await page.mouse.move(place.x + 60, place.y + 200, { steps: 5 });
  await page.mouse.up();
  await page.mouse.move(place.x + 80, place.y + 220, { steps: 3 });
  await page.keyboard.press('Escape');
  await expect(record).toBeHidden();
  await drop(page, main, [epub('Emma', 'Jane Austen')]);
  await expect(person.books).toHaveCount(2);
  expect(sent).toBe(1);
});
