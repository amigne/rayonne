import { comic, png } from './books';
import { expect, test, unique } from './fixtures';

// The cover of a document, chosen among the images that are available.
test('a cover is chosen, seen before it is saved, and kept', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Covers'));
  const info =
    '<ComicInfo><Pages><Page Image="0"/><Page Image="2" Type="FrontCover"/></Pages></ComicInfo>';
  await person.addBooks(comic('Nemo', 4, info));
  const edit = async () => {
    const record = await person.open('Nemo');
    await record.getByRole('button', { name: person.t('edit_metadata'), exact: true }).click();
    const form = person.dialog(person.t('edit_metadata'));
    return form.getByRole('group', { name: person.t('cover_choice'), exact: true });
  };
  let sent = 0;
  page.on('request', (request) => {
    if (request.method() === 'PUT' && request.url().endsWith('/cover')) sent += 1;
  });
  const option = (key: string) =>
    choice.getByRole('radio', { name: person.t(key).replace('{format}', 'CBZ') });

  const choice = await edit();
  await expect(option('cover_current')).toBeChecked();
  await option('cover_first_image').check();
  await expect(option('cover_named')).toBeVisible();
  // With the keyboard, from one to the other.
  await page.keyboard.press('ArrowUp');
  await expect(option('cover_named')).toBeChecked();

  // A dropped image does not become a book, nor a file of this one.
  const image = png(500, 700, [20, 90, 160]).toString('base64');
  const files = await page.evaluateHandle((content) => {
    const bytes = Uint8Array.from(atob(content), (letter) => letter.charCodeAt(0));
    const data = new DataTransfer();
    data.items.add(new File([bytes], 'mine.png', { type: 'image/png' }));
    return data;
  }, image);
  await choice.dispatchEvent('dragover', { dataTransfer: files });
  await choice.dispatchEvent('drop', { dataTransfer: files });
  await expect(option('new_cover')).toBeChecked();
  await expect(choice.getByText('500 × 700')).toBeVisible();

  // The server does not go to its own network for someone.
  await choice.getByLabel(person.t('cover_address')).fill('http://127.0.0.1/a.png');
  await page.keyboard.press('Enter');
  await expect(choice.getByRole('alert')).toHaveText(person.t('rejected_image_address'));
  await expect(option('new_cover')).toBeChecked();
  expect(sent).toBe(0);

  const form = person.dialog(person.t('edit_metadata'));
  await form.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(form).toHaveCount(0);
  expect(sent).toBe(1);
  await expect(page.locator('.notice')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(person.books).toHaveCount(1);
});
