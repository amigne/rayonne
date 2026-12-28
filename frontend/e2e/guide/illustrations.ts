import { join, resolve } from 'node:path';
import type { Locale } from '../../src/lib/i18n';
import { administrator, expect, newPassword, Person, test } from '../fixtures';
import { samples, works } from './books';

const folder = resolve(import.meta.dirname, '../../../docs/users');

const texts: Record<Locale, { library: string; other: string; word: string; note: string }> = {
  fr: {
    library: 'Romans',
    other: 'Bandes dessinées',
    word: 'phénomène',
    note: 'Le début du mystère.',
  },
  en: { library: 'Novels', other: 'Comics', word: 'phenomenon', note: 'The mystery begins.' },
};

test('illustrations', async ({ browser, page, language }) => {
  const person = new Person(page, language);
  const { library, other, word, note } = texts[language];
  const [first] = works[language];
  const save = async (name: string): Promise<void> => {
    // Nothing that moves, and nothing under the pointer.
    await page.mouse.move(0, 0);
    await page.waitForTimeout(800);
    const path = join(folder, language, 'images', `${name}.png`);
    await page.screenshot({ path, animations: 'disabled', caret: 'hide' });
  };

  await person.signIn(administrator());

  await person.button('new_library').click();
  const creation = person.dialog(person.t('new_library'));
  await creation.getByLabel(person.t('library_name')).fill(library);
  await save('new-library');
  await creation.getByRole('button', { name: person.t('create'), exact: true }).click();
  await expect(person.heading(library)).toBeVisible();

  await person.addBook.click();
  const adding = person.dialog(person.t('add_book'));
  await adding.locator('input[type=file]').setInputFiles(await samples(browser, language));
  await expect(adding.getByText(person.t('upload_ok'))).toHaveCount(works[language].length);
  await save('add-books');
  await adding.locator('.actions').getByRole('button').click();
  await expect(page.locator('.booklist img.cover')).toHaveCount(works[language].length);
  await save('library');

  // The text of the books is read in the background.
  const box = page.getByRole('searchbox').first();
  await expect(async () => {
    await box.fill('');
    // Without a pause, it would be the same search, whose results are known.
    await expect(page.locator('.booklist img.cover').first()).toBeVisible();
    await box.fill(word);
    await expect(page.locator('mark').first()).toBeVisible({ timeout: 4000 });
  }).toPass({ timeout: 90_000 });
  await save('search');
  await box.fill('');

  const record = await person.open(first.title);
  await save('book');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  const text = page.frameLocator('.reader__epub iframe').locator('p').first();
  await expect(text).toBeVisible();
  await save('reading');
  await text.evaluate((paragraph, selected) => {
    const node = paragraph.firstChild as Text;
    const start = node.data.indexOf(selected);
    const range = paragraph.ownerDocument.createRange();
    range.setStart(node, start);
    range.setEnd(node, start + selected.length);
    const selection = paragraph.ownerDocument.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
  }, first.text.split(', ')[1]);
  await person.button('highlight').click();
  // Its name has the number of annotations, which shows that this one is saved.
  await page.getByRole('button', { name: `${person.t('annotations')} (1)` }).click();
  const field = page.getByPlaceholder(person.t('note_ph'));
  await field.fill(note);
  await field.blur();
  await save('annotations');
  await person.button('back').click();
  await page.keyboard.press('Escape');

  const invited = 'lea@example.org';
  const { token } = await (
    await page.request.post('/api/auth/login', { data: administrator() })
  ).json();
  const headers = { authorization: `Bearer ${token}` };
  await page.request.post('/api/admin/users', {
    headers,
    data: { email: invited, password: newPassword() },
  });
  await person.share(invited, 'role_read');
  await save('share');
  await page.keyboard.press('Escape');

  await person.button('view_shelves').click();
  // The last one, so that the others stay in sight.
  const spine = page.locator('.spine').filter({ hasText: first.title });
  await spine.hover();
  await expect(page.locator('.taken')).toHaveCount(1);
  await page.waitForTimeout(1200);
  await page.screenshot({ path: join(folder, language, 'images/shelves.png') });
  await person.button('view_grid').click();

  await person.createLibrary(other);
  await page.getByRole('button', { name: person.t('combine_libraries') }).click();
  const catalogue = person.dialog(person.t('new_catalogue'));
  for (const name of [library, other]) await catalogue.getByLabel(name).check();
  await catalogue
    .getByLabel(person.t('catalogue_name'))
    .fill(language === 'fr' ? 'À la maison' : 'At home');
  await save('catalogue');
  // Escape would ask first, since it is filled in.
  await catalogue.getByRole('button', { name: person.t('cancel') }).click();

  await person.administer('invitations');
  await save('administration');
});
