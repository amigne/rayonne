import type { Page } from '@playwright/test';
import { epub } from './books';
import { expect, test, unique, type Person } from './fixtures';

const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const name = (n: number) => `Book ${String(n).padStart(4, '0')}`;

/** Answers with a long list, without a file for each book. */
async function longList(page: Page, list: { numbers: number[] }): Promise<void> {
  await page.route('**/api/books?*', async (route) => {
    const query = new URL(route.request().url()).searchParams;
    const [offset, limit] = [Number(query.get('offset')), Number(query.get('limit'))];
    const books = list.numbers.slice(offset, offset + limit).map((n) => ({
      id: id(n),
      library_id: query.get('library') ?? id(0),
      type: 'book',
      title: name(n),
      authors: ['Ada'],
      series: null,
      series_index: 1,
      issue: null,
      tags: [],
      languages: [],
      publisher: null,
      published: null,
      added: '2026-01-01T00:00:00Z',
      formats: ['EPUB'],
      pages: 200,
      has_cover: false,
      cover_color: null,
      status: 'unread',
      rating: null,
      to_check: false,
    }));
    await route.fulfill({
      json: { books, total: list.numbers.length, limit, offset, to_check: 0 },
    });
  });
}

/** The books below the bar and in the window, even in part, or the one that the carousel shows. */
const onScreen = (page: Page) =>
  page.evaluate(() => {
    const caption = document.querySelector('.caption .title');
    if (caption) {
      const { top } = document.querySelector('.covers')!.getBoundingClientRect();
      return [caption.textContent!.trim(), top < window.innerHeight ? 'seen' : 'too low'];
    }
    const bar = document.querySelector('.appbar')!.getBoundingClientRect().bottom;
    return [...document.querySelectorAll<HTMLElement>('.booklist [data-book]')]
      .filter((book) => {
        const { top, bottom } = book.getBoundingClientRect();
        return bottom > bar + 2 && top < window.innerHeight - 2;
      })
      .map((book) => book.dataset.book!);
  });

/** Waits until all that comes above the books is there, and nothing moves. */
async function settled(page: Page): Promise<string[]> {
  await expect(page.locator('#for-you')).toBeAttached();
  let last: string[] = [];
  await expect(async () => {
    const before = await onScreen(page);
    await page.waitForTimeout(300);
    last = await onScreen(page);
    expect(last).toEqual(before);
  }).toPass();
  return last;
}

async function show(person: Person, library: string): Promise<void> {
  await person.openSidebar();
  await person.page.getByRole('button', { name: library, exact: true }).click();
  await expect(person.heading(library)).toBeVisible();
}

for (const mode of ['grid', 'list', 'shelves', 'carousel']) {
  test(`the same books are on screen after a reload: ${mode}`, async ({ person }) => {
    const { page } = person;
    const list = { numbers: Array.from({ length: 1000 }, (_, i) => 2 * i + 2) };
    await longList(page, list);
    await person.createLibrary(unique('First'));
    const second = unique('Second');
    await person.createLibrary(second);
    // What is above the books comes last, as on a slow server.
    await page.route('**/api/recommendations', async (route) => {
      await new Promise((resolve) => setTimeout(resolve, 700));
      await route.continue();
    });
    const saved = page.waitForResponse((answer) => answer.url().endsWith('/me/display'));
    await person.button(mode === 'grid' ? 'view_list' : `view_${mode}`).click();
    await saved;
    if (mode === 'grid') {
      const again = page.waitForResponse((answer) => answer.url().endsWith('/me/display'));
      await person.button('view_grid').click();
      await again;
    }
    await settled(page);

    if (mode === 'carousel') {
      const covers = page.locator('.covers');
      const step = await covers.evaluate((e) => (e.scrollWidth - e.clientWidth) / 999);
      await covers.evaluate((e, left) => e.scrollTo({ left, behavior: 'instant' }), step * 432);
      await expect(page.locator('.caption .title')).toHaveText(name(866));
    } else {
      await page.evaluate(() => {
        const list = document.querySelector('.booklist .all')!.getBoundingClientRect();
        window.scrollTo(0, list.top + window.scrollY + list.height * 0.43);
      });
    }
    const before = await settled(page);
    expect(before).not.toEqual([]);
    expect(before).not.toContain(id(2));

    await page.reload();
    await expect(person.heading(second)).toBeVisible();
    expect(await settled(page)).toEqual(before);

    // Books were added before them.
    list.numbers = [1, 3, 5, 7, 9, 11, 13, ...list.numbers];
    await page.reload();
    const after = await settled(page);
    expect(after.some((book) => before.includes(book))).toBe(true);
    if (mode === 'list' || mode === 'carousel') expect(after).toEqual(before);

    // The window has another size.
    const { width, height } = page.viewportSize()!;
    await page.setViewportSize({ width: Math.round(width * 0.8), height });
    await page.reload();
    expect((await settled(page)).some((book) => before.includes(book))).toBe(true);
  });
}

test('the libraries, the filters and the search are found again after a reload', async ({
  person,
}) => {
  const { page } = person;
  const [one, two, three] = [unique('One'), unique('Two'), unique('Three')];
  for (const library of [one, two, three]) await person.createLibrary(library);
  await person.addBooks(epub('Alpha', 'Ada'), epub('Beta', 'Bob'));
  await show(person, two);
  await show(person, three);
  await page.reload();
  await expect(person.heading(three)).toBeVisible();
  await expect(person.books).toHaveText(['Alpha', 'Beta']);

  // Another tab has its own.
  const other = await page.context().newPage();
  await other.goto('/');
  await expect(other.getByRole('heading', { name: three, exact: true })).toBeVisible();
  await other.locator('.sidebar').waitFor({ state: 'attached' });
  const toggle = other.locator('.nav-toggle');
  if (await toggle.isVisible()) await toggle.click();
  await other.getByRole('button', { name: one, exact: true }).click();
  await expect(other.getByRole('heading', { name: one, exact: true })).toBeVisible();
  await page.reload();
  await expect(person.heading(three)).toBeVisible();
  await other.reload();
  await expect(other.getByRole('heading', { name: one, exact: true })).toBeVisible();
  // A new one has the last that was chosen.
  await other.close();
  const later = await page.context().newPage();
  await later.goto('/');
  await expect(later.getByRole('heading', { name: one, exact: true })).toBeVisible();
  await later.close();

  await page.getByRole('searchbox').fill('Beta');
  await expect(page.getByText('Alpha')).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole('searchbox')).toHaveValue('Beta');
  await expect(page.getByText('Beta').first()).toBeVisible();
  await expect(page.getByText('Alpha')).toHaveCount(0);
  await page.getByRole('searchbox').fill('');
  await expect(person.books).toHaveText(['Alpha', 'Beta']);

  await person.menu('add_filter', 'formats');
  await page.getByRole('checkbox', { name: 'EPUB' }).check();
  await expect(person.button('clear_filters')).toBeVisible();
  await page.reload();
  await expect(person.books).toHaveText(['Alpha', 'Beta']);
  await expect(page.locator('.toolrow').getByText('EPUB')).toBeVisible();
  await person.button('clear_filters').click();
  await expect(page.locator('.toolrow').getByText('EPUB')).toHaveCount(0);

  // Several libraries, then all of them.
  await person.openSidebar();
  await person.button('combine_libraries').click();
  const dialog = person.dialog(person.t('new_catalogue'));
  await dialog.getByRole('checkbox', { name: two }).check();
  await dialog.getByRole('checkbox', { name: three }).check();
  await dialog.getByRole('button', { name: person.t('show'), exact: true }).click();
  const both = person.heading(`2 ${person.t('some_libraries')}`);
  await expect(both).toBeVisible();
  await page.reload();
  await expect(both).toBeVisible();
  await person.openSidebar();
  await person.button('combine_libraries').click();
  await dialog.getByRole('checkbox', { name: three }).check();
  await dialog.getByLabel(person.t('catalogue_name')).fill('Mine');
  await dialog.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(person.heading('Mine')).toBeVisible();
  await page.reload();
  await expect(person.heading('Mine')).toBeVisible();
  await show(person, person.t('all_libraries'));
  await page.reload();
  await expect(person.heading(person.t('all_libraries'))).toBeVisible();
});

test('nothing is left for the next account, nor of a library that is gone', async ({
  person,
  newAccount,
}) => {
  const { page } = person;
  const [one, two] = [unique('One'), unique('Two')];
  await person.createLibrary(one);
  await person.createLibrary(two);
  await page.getByRole('searchbox').fill('moon');
  await page.reload();
  await expect(person.heading(two)).toBeVisible();

  // The server no longer gives it.
  await page.route('**/api/libraries', async (route) => {
    const answer = await route.fetch();
    const all = await answer.json();
    all.libraries = all.libraries.filter((library: { name: string }) => library.name !== two);
    await route.fulfill({ response: answer, json: all });
  });
  await page.reload();
  await expect(person.heading(one)).toBeVisible();
  await expect(page.getByRole('searchbox')).toHaveValue('');
  await expect(page.getByRole('alert')).toHaveCount(0);

  await person.signOut();
  const kept = await page.evaluate(() => [
    ...Object.keys(localStorage),
    ...Object.keys(sessionStorage),
  ]);
  expect(kept.filter((key) => key.startsWith('rayonne_'))).toEqual([]);
  await person.fillSignIn(await newAccount());
  await expect(person.button('account')).toBeVisible();
  await expect(page.getByRole('searchbox')).toHaveValue('');
});
