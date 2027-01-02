import { comic, epub, pdf } from './books';
import { expect, openRead, test, unique } from './fixtures';

test('opening a book at one of its chapters', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Contents'));
  await person.addBooks(epub('Ulysses', 'James Joyce', 12, 'The end'), pdf('Atlas'));
  const frame = page.frameLocator('.reader__epub iframe');
  const shown = (name: string) =>
    expect(frame.getByRole('heading', { name, exact: true })).toBeInViewport();

  const record = await openRead(person, 'Ulysses', 'Chapter 3');
  // The files come first: the list of the chapters can be long.
  const titles = await record.getByRole('heading', { level: 3 }).allTextContents();
  const formats = titles.indexOf(person.t('formats'));
  expect(formats).toBeGreaterThan(-1);
  expect(titles[formats + 1]).toContain(person.t('contents'));
  const chapters = record.getByRole('button', { name: /^Chapter/ });
  await expect(chapters).toHaveCount(8);
  await chapters.nth(2).click();
  await shown('Chapter 3');
  await person.button('next').click();
  await shown('Chapter 4');
  await person.button('back').click();

  // Below the first ones, inside a chapter.
  await expect(chapters).toHaveCount(8);
  await record.getByRole('button', { name: `${person.t('show_more')} (5)` }).click();
  await expect(chapters).toHaveCount(12);
  await record.getByRole('button', { name: 'The end', exact: true }).click();
  await shown('The end');
  await person.button('resume_reading').click();
  // The place stays when the window changes at that moment, and when pages are doubled.
  const { width, height } = page.viewportSize()!;
  await page.setViewportSize({ width: width - 60, height: height - 80 });
  await shown('Chapter 4');
  await person.button('double_page').click();
  await shown('Chapter 4');
  await page.setViewportSize({ width, height });
  await shown('Chapter 4');
  await person.button('back').click();

  // Nothing is shown for a file without a table.
  await record.getByRole('button', { name: person.t('close') }).click();
  await expect(record).toBeHidden();
  await person.open('Atlas');
  await expect(record.getByRole('heading', { name: person.t('formats') })).toBeVisible();
  for (const name of ['contents', 'articles']) {
    await expect(record.getByRole('heading', { name: person.t(name) })).toHaveCount(0);
  }
});

for (const file of [pdf('Science'), comic('Science')]) {
  test(`listing the articles of ${file.name}, then finding one`, async ({ person }) => {
    const { page } = person;
    await person.createLibrary(unique('Kiosk'));
    await person.addBooks(file);
    const record = await person.open('Science');
    await record.getByRole('button', { name: person.t('edit_metadata') }).click();
    const form = person.dialog(person.t('edit_metadata'));
    await form.locator('select').first().selectOption('magazine');
    await form.getByLabel(person.t('issue_title'), { exact: true }).fill('Science');
    await form.getByRole('button', { name: person.t('save'), exact: true }).click();
    await expect(form).toBeHidden();

    await record.getByRole('button', { name: person.t('add_articles') }).click();
    const dialog = person.dialog(person.t('articles'));
    const article = (n: number) =>
      dialog.getByRole('group', {
        name: person.t('article_n').replace('{n}', `${n}`),
        exact: true,
      });
    const fill = async (n: number, title: string, author: string, at: string) => {
      const field = (key: string) => article(n).getByLabel(person.t(key), { exact: true });
      await field('book_title').fill(title);
      await field('authors').fill(author);
      await field('article_section').fill('Space');
      await field('article_page').fill(at);
    };
    const add = dialog.getByRole('button', { name: person.t('add_article') });
    await fill(1, 'Moons of Saturn', 'Vera Rubin', '3');
    await add.click();
    await fill(2, 'Dark matter', 'Fritz Zwicky', '2');
    await add.click();
    await article(3)
      .getByRole('button', { name: person.t('remove'), exact: true })
      .last()
      .click();
    await article(2)
      .getByRole('button', { name: person.t('move_up') })
      .click();
    await expect(article(1).getByRole('button', { name: person.t('move_down') })).toBeFocused();
    await dialog.getByRole('button', { name: person.t('save'), exact: true }).click();
    await expect(dialog).toBeHidden();
    const listed = record.getByRole('button', { name: /^(Dark matter|Moons of Saturn)$/ });
    await expect(listed).toHaveText(['Dark matter', 'Moons of Saturn']);
    await expect(record).toContainText(`Vera Rubin · ${person.t('page')} 3`);
    await expect(record.getByRole('heading', { name: 'Space', exact: true })).toHaveCount(1);
    await listed.last().click();
    await expect(page.locator('.reader__bar')).toContainText('3 / 4');
    await person.button('back').click();
    await expect(listed).toHaveCount(2);
    await record.getByRole('button', { name: person.t('close') }).click();
    await expect(record).toBeHidden();

    // The author of an article finds it, but is not one of the issue.
    await page.getByRole('searchbox').fill('zwicky');
    const found = page.locator('main').getByRole('button', { name: /Dark matter/ });
    await found.click();
    await expect(page.locator('.reader__bar')).toContainText('2 / 4');
  });
}
