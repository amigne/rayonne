import type { Page } from '@playwright/test';
import { comic, epub, pdf, type Sample } from './books';
import { expect, test, unique } from './fixtures';

const readers: { book: Sample; title: string; shown: (page: Page, n: number) => unknown }[] = [
  {
    title: 'Ulysses',
    book: epub('Ulysses', 'James Joyce'),
    shown: (page, n) =>
      expect(
        page.frameLocator('.reader__epub iframe').getByRole('heading', { name: `Chapter ${n}` }),
      ).toBeInViewport(),
  },
  {
    title: 'Atlas',
    book: pdf('Atlas'),
    shown: async (page, n) => {
      await expect(page.locator('.reader__bar')).toContainText(`${n} / 4`);
      await expect(page.locator('.pdfViewer').getByText(`Sheet ${n}`)).toBeInViewport();
    },
  },
  {
    title: 'Tintin',
    book: comic('Tintin'),
    shown: async (page, n) => {
      await expect(page.locator('.reader__bar')).toContainText(`${n} / 4`);
      const image = page.getByRole('img', { name: `Page ${n}`, exact: true });
      await expect(image).toBeInViewport();
      expect(await image.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(200);
    },
  },
];

for (const { title, book, shown } of readers) {
  test(`reading ${book.name}, and resuming later`, async ({ newPerson, newAccount }) => {
    const account = await newAccount();
    const reader = await newPerson();
    await reader.signIn(account);
    await reader.createLibrary(unique('Reading'));
    await reader.addBooks(book);

    const record = await reader.open(title);
    await record.getByRole('button', { name: reader.t('read'), exact: true }).click();
    await shown(reader.page, 1);
    await reader.button('next').click();
    await shown(reader.page, 2);
    await reader.button('next').click();
    await shown(reader.page, 3);
    await reader.button('prev').click();
    await shown(reader.page, 2);
    await reader.button('next').click();
    await shown(reader.page, 3);
    await reader.button('back').click();
    await expect(reader.dialog(title)).toBeVisible();

    // From another browser, so that only the server knows the place.
    const later = await newPerson();
    await later.signIn(account);
    const same = await later.open(title);
    await same.getByRole('button', { name: later.t('read'), exact: true }).click();
    await shown(later.page, 3);
  });
}
