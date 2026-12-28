import { epub } from './books';
import { expect, goThrough, test, unique, type Person } from './fixtures';

const entry = (person: Person, name: string) =>
  person.page.locator('.nav').getByRole('button', { name, exact: true });
const told = (person: Person, key: string, title: string, name = '') =>
  person.page.getByRole('group', {
    name: person.t(key).replace('{title}', title).replace('{name}', name),
  });

test('dragging a book onto another library, and back', async ({ person }) => {
  test.skip(person.page.viewportSize()!.width < 800, 'the libraries are not on screen');
  const { page } = person;
  const [novels, essays] = [unique('Novels'), unique('Essays')];
  await person.createLibrary(essays);
  await person.createLibrary(novels);
  await person.addBooks(epub('Emma', 'Jane Austen'));
  await expect(person.books).toHaveCount(1);

  for (const mode of ['grid', 'list', 'shelves']) {
    await person.button(`view_${mode}`).click();
    const book = page.locator('[data-book]');
    await expect(book).toHaveCount(1);
    const from = (await book.boundingBox())!;
    await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
    await page.mouse.down();
    await page.mouse.move(from.x + from.width / 2 + 20, from.y + from.height / 2 + 20);
    // Only the other library takes it.
    await expect(entry(person, essays)).toHaveClass(/accepts/);
    await expect(entry(person, novels)).not.toHaveClass(/accepts/);
    const to = (await entry(person, essays).boundingBox())!;
    await page.mouse.move(to.x + 30, to.y + to.height / 2, { steps: 5 });
    await expect(page.locator('.carried')).toContainText(essays);
    await page.mouse.up();
    const notice = told(person, 'moved_to', 'Emma', essays);
    await expect(notice).toBeVisible();
    await expect(page.locator('[data-book]')).toHaveCount(0);
    // Nothing was opened, and the same library is on screen.
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await expect(person.heading(novels)).toBeVisible();
    await notice.getByRole('button', { name: person.t('undo') }).click();
    await expect(page.locator('[data-book]')).toHaveCount(1);
  }

  // Dropped where it is, or beside: nothing happens, not even a click.
  await person.button('view_grid').click();
  const from = (await page.locator('[data-book]').boundingBox())!;
  await page.mouse.move(from.x + 40, from.y + 40);
  await page.mouse.down();
  await page.mouse.move(from.x + 80, from.y + 80, { steps: 3 });
  await expect(page.locator('.carried')).toBeVisible();
  await page.mouse.up();
  await expect(page.locator('.carried')).toBeHidden();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect(page.locator('[data-book]')).toHaveCount(1);
});

test('moving a book from its page, with the keyboard only', async ({ person }) => {
  const { page } = person;
  const [novels, essays] = [unique('Novels'), unique('Essays')];
  await person.createLibrary(essays);
  await person.createLibrary(novels);
  await person.addBooks(epub('Emma', 'Jane Austen'));
  await person.open('Emma');
  await person.button('move_to').focus();
  await page.keyboard.press('Enter');
  const dialog = person.dialog(person.t('move_to'));
  await goThrough(dialog);
  // Only the dialog closes.
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(person.button('move_to')).toBeFocused();
  await page.keyboard.press('Enter');
  const target = dialog.getByRole('button', { name: essays });
  while (!(await target.evaluate((e) => e === document.activeElement))) {
    await page.keyboard.press('Tab');
  }
  await page.keyboard.press('Enter');
  await expect(told(person, 'moved_to', 'Emma', essays)).toBeVisible();
  await expect(person.books).toHaveCount(0);
  await person.openSidebar();
  await entry(person, essays).click();
  await expect(person.books).toHaveCount(1);
});
