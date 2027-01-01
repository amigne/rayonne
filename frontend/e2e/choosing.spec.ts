import { epub } from './books';
import { expect, test, unique, type Person } from './fixtures';

// Choosing several books as in a file manager, then acting on all of them.
const some = (count: number) =>
  Array.from({ length: count }, (_, i) =>
    epub(`Book ${`${i + 1}`.padStart(3, '0')}`, 'Jane Austen'),
  );
const entry = (person: Person, name: string) =>
  person.page.locator('.nav').getByRole('button', { name, exact: true });
const book = (person: Person, number: number) =>
  person.page.locator('[data-book]', { hasText: `Book ${`${number}`.padStart(3, '0')}` });
/** The numbers of the books chosen, among those in the page. */
const chosen = (person: Person) =>
  person.page
    .locator('[data-book][aria-pressed="true"]')
    .evaluateAll((all) => all.map((one) => parseInt(/Book (\d+)/.exec(one.textContent!)![1])));
const status = (person: Person) => person.page.locator('.choice [role="status"]');
const total = (person: Person) => person.page.locator('.page-head .sub');
const notice = (person: Person, text: string) =>
  person.page.locator('.notice', { hasText: text }).last();

/** Draws a rectangle between two points. */
async function draw(person: Person, from: [number, number], to: [number, number]): Promise<void> {
  const { mouse } = person.page;
  await mouse.move(...from);
  await mouse.down();
  await mouse.move(...to, { steps: 5 });
  await expect(person.page.locator('.rectangle')).toBeVisible();
  await mouse.up();
  await expect(person.page.locator('.rectangle')).toHaveCount(0);
}

test('rectangles, clicks and ranges choose books', async ({ person }) => {
  test.skip(person.page.viewportSize()!.width < 800, 'needs a mouse');
  const { page } = person;
  await person.createLibrary(unique('Novels'));
  await person.addBooks(...some(8));
  await expect(person.books).toHaveCount(8);
  const box = async (number: number) => (await book(person, number).boundingBox())!;

  // From the space beside the first book to the second one.
  let [one, two] = [await box(1), await box(2)];
  await draw(person, [one.x - 6, one.y + 40], [two.x + 20, two.y + 60]);
  await expect.poll(() => chosen(person)).toEqual([1, 2]);
  await expect(status(person)).toContainText('2');
  // Another one adds, with Ctrl.
  const three = await box(3);
  await page.keyboard.down('Control');
  await draw(person, [three.x - 6, three.y + 40], [three.x + 20, three.y + 60]);
  await expect.poll(() => chosen(person)).toEqual([1, 2, 3]);
  await book(person, 2).click();
  await expect.poll(() => chosen(person)).toEqual([1, 3]);
  await page.keyboard.up('Control');

  // The choice stays in another display; there, a rectangle starts beside the title.
  await person.button('view_list').click();
  await expect.poll(() => chosen(person)).toEqual([1, 3]);
  const row = async (number: number) =>
    (await page.locator('.row', { has: book(person, number) }).boundingBox())!;
  [one, two] = [await row(4), await row(6)];
  const x = one.x + one.width - 30;
  await draw(person, [x, one.y + 10], [x - 40, two.y + 10]);
  await expect.poll(() => chosen(person)).toEqual([4, 5, 6]);
  await expect(page.getByRole('dialog')).toHaveCount(0);

  // Ranges, from the last book clicked.
  await book(person, 2).click({ modifiers: ['Control'] });
  await book(person, 5).click({ modifiers: ['Shift'] });
  await expect.poll(() => chosen(person)).toEqual([2, 3, 4, 5]);
  await book(person, 7).click({ modifiers: ['Control'] });
  await book(person, 8).click({ modifiers: ['Control', 'Shift'] });
  await expect.poll(() => chosen(person)).toEqual([2, 3, 4, 5, 7, 8]);
  await page.keyboard.press('Escape');
  await expect.poll(() => chosen(person)).toEqual([]);

  // Without a key, a click opens the book.
  await book(person, 3).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toHaveCount(0);
});

test('choosing books with the keyboard only', async ({ person }) => {
  const { page } = person;
  const [novels, essays] = [unique('Novels'), unique('Essays')];
  await person.createLibrary(essays);
  await person.createLibrary(novels);
  await person.addBooks(...some(6));
  await expect(person.books).toHaveCount(6);
  await person.button('view_list').click();
  await book(person, 1).focus();
  await page.keyboard.press('ArrowDown');
  await expect(book(person, 2)).toBeFocused();
  await page.keyboard.press('Space');
  await expect.poll(() => chosen(person)).toEqual([2]);
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await page.keyboard.press('Shift+ArrowDown');
  await page.keyboard.press('Shift+ArrowDown');
  await expect.poll(() => chosen(person)).toEqual([2, 3, 4]);
  await page.keyboard.press('Control+a');
  await expect.poll(() => chosen(person)).toEqual([1, 2, 3, 4, 5, 6]);
  await page.keyboard.press('Home');
  await page.keyboard.press('Space');
  await expect.poll(() => chosen(person)).toEqual([2, 3, 4, 5, 6]);

  // To the trash, and the focus stays in the list.
  await page.keyboard.press('Delete');
  await expect(total(person)).toContainText('1 ');
  await expect(book(person, 1)).toBeFocused();
  await notice(person, person.t('trashed_many').split('{')[0])
    .getByRole('button', { name: person.t('undo') })
    .press('Enter');
  await expect(total(person)).toContainText('6 ');

  // The menu of the actions.
  await book(person, 1).focus();
  await page.keyboard.press('Shift+End');
  await expect.poll(() => chosen(person)).toEqual([1, 2, 3, 4, 5, 6]);
  await page.keyboard.press('Shift+F10');
  await expect(
    page.getByRole('menuitem', { name: person.t('move_to'), exact: true }),
  ).toBeFocused();
  await page.keyboard.press('Enter');
  const dialog = person.dialog(person.t('move_to'));
  await dialog.getByRole('button', { name: essays }).press('Enter');
  await expect(total(person)).toContainText(/(^|\D)0 /);
  await person.openSidebar();
  await entry(person, essays).click();
  await expect(person.books).toHaveCount(6);
});

test('hundreds of books go to another library or to the trash, and come back', async ({
  person,
}, info) => {
  test.skip(!['french', 'firefox'].includes(info.project.name), 'one language is enough');
  test.setTimeout(240_000);
  const { page } = person;
  const [novels, essays] = [unique('Novels'), unique('Essays')];
  await person.createLibrary(essays);
  await person.createLibrary(novels);
  const all = some(200);
  // A few at a time, for slow computers.
  for (let first = 0; first < 200; first += 50) {
    await person.addBooks(...all.slice(first, first + 50));
  }
  await expect(total(person)).toContainText('200 ');
  await person.button('view_list').click();
  await page.reload();
  await expect(book(person, 1)).toBeVisible();

  // Most of them were never on screen.
  await book(person, 1).click({ modifiers: ['Control'] });
  await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
  await book(person, 200).click({ modifiers: ['Shift'] });
  await expect(status(person)).toContainText('200 ');

  const from = (await book(person, 198).boundingBox())!;
  await page.mouse.move(from.x + 10, from.y + from.height / 2);
  await page.mouse.down();
  await page.mouse.move(from.x + 40, from.y + 10, { steps: 3 });
  await expect(page.locator('.carried')).toContainText('200 ');
  const to = (await entry(person, essays).boundingBox())!;
  await page.mouse.move(to.x + 30, to.y + to.height / 2, { steps: 5 });
  await expect(page.locator('.carried')).toContainText(essays);
  await page.mouse.up();
  await expect(total(person)).toContainText(/(^|\D)0 /, { timeout: 60_000 });
  await expect(status(person)).toHaveText('');
  const undo = (key: string) =>
    notice(person, person.t(key).split('{')[0])
      .getByRole('button', { name: person.t('undo') })
      .click();
  await undo('moved_to_many');
  await expect(total(person)).toContainText('200 ', { timeout: 60_000 });

  // All those of the list.
  await page.evaluate(() => window.scrollTo(0, 0));
  await book(person, 1).focus();
  await page.keyboard.press('Control+a');
  await expect(status(person)).toContainText('200 ');
  await page.keyboard.press('Delete');
  await expect(total(person)).toContainText(/(^|\D)0 /);
  await undo('trashed_many');
  await expect(total(person)).toContainText('200 ');
});

test('those who only read a library cannot choose its books', async ({
  person,
  newAccount,
  newPerson,
}) => {
  const novels = unique('Novels');
  await person.createLibrary(novels);
  await person.addBooks(...some(2));
  await expect(person.books).toHaveCount(2);
  const [account, reader] = [await newAccount(), await newPerson()];
  await person.share(account.email, 'role_read');
  await reader.signIn(account);
  await reader.openSidebar();
  await entry(reader, novels).click();
  await expect(reader.books).toHaveCount(2);
  await book(reader, 1).focus();
  await reader.page.keyboard.press('Control+a');
  await book(reader, 2).click({ modifiers: ['Control'] });
  // It opens, as any click does.
  await expect(reader.page.getByRole('dialog')).toBeVisible();
  await expect(reader.page.locator('[aria-pressed="true"][data-book]')).toHaveCount(0);
});
