import { epub, pdf } from './books';
import { drop } from './drag';
import { expect, goThrough, openRead, test, unique } from './fixtures';

test('giving a file to a book, then replacing it', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Novels'));
  await person.addBooks(epub('Emma', 'Jane Austen'), epub('Persuasion', 'Jane Austen'));
  const record = await person.open('Emma');
  const files = record.locator('.files .file');
  await expect(files).toHaveText(['EPUB']);
  const said = (key: string, format: string) =>
    page.getByText(person.t(key).replace('{format}', format).replace('{title}', 'Emma'));
  const question = person.dialog(person.t('format_replace').replace('{format}', 'EPUB'));

  // Another format, shown at once.
  await drop(page, record.locator('.hero'), [pdf('Emma')], false);
  await expect(record.locator('.drop')).toHaveText(
    person.t('format_drop_add').replace('{format}', 'PDF').replace('{name}', 'Emma'),
  );
  await drop(page, record.locator('.hero'), [epub('Emma', 'Jane Austen')], false);
  await expect(record.locator('.drop')).toHaveText(
    person.t('format_drop_replace').replace('{format}', 'EPUB').replace('{name}', 'Emma'),
  );
  await drop(page, record.locator('.hero'), [pdf('Emma')]);
  await expect(said('format_added', 'PDF')).toBeVisible();
  await expect(files).toHaveText(['EPUB', 'PDF']);

  // The same format: nothing changes until the user agrees.
  const other = { ...epub('Other title', 'Someone', 2), name: 'Second edition.epub' };
  await drop(page, record.locator('.hero'), [other]);
  await expect(question).toContainText('Second edition.epub');
  await expect(question).toContainText('Emma.epub');
  await question.getByRole('button', { name: person.t('cancel') }).click();
  await expect(question).toBeHidden();
  await expect(record).toBeVisible();
  await record.locator('input[type=file]').setInputFiles(other);
  await question.getByRole('button', { name: person.t('format_replace_yes') }).click();
  await expect(said('format_replaced', 'EPUB')).toBeVisible();
  await expect(record.getByRole('heading', { name: 'Emma' })).toBeVisible();

  // Two files of one format, then one that another book has.
  await drop(page, record.locator('.hero'), [epub('One', 'A'), epub('Two', 'A')]);
  await expect(page.getByRole('alert').getByText(person.t('format_twice'))).toBeVisible();
  await drop(page, record.locator('.hero'), [epub('Persuasion', 'Jane Austen')]);
  await question.getByRole('button', { name: person.t('format_replace_yes') }).click();
  const elsewhere = person.dialog(person.t('format_elsewhere'));
  await expect(elsewhere).toContainText('Persuasion');
  await elsewhere.getByRole('button', { name: person.t('cancel') }).click();

  // No book was added behind the record.
  await record.getByRole('button', { name: person.t('close') }).click();
  await expect(person.books).toHaveCount(2);
});

test('readers cannot give a file to a book', async ({ person, newPerson, newAccount }) => {
  const shared = unique('Shared');
  await person.createLibrary(shared);
  await person.addBooks(epub('Emma', 'Jane Austen'));
  const account = await newAccount();
  await person.share(account.email, 'role_read');
  const reader = await newPerson();
  await reader.signIn(account);
  const record = await reader.open('Emma');
  await expect(record.getByRole('button', { name: reader.t('format_add') })).toHaveCount(0);
  await drop(reader.page, record.locator('.hero'), [pdf('Emma')]);
  await expect(reader.page.getByRole('alert')).toContainText(
    reader.t('drop_refused').replace('{name}', shared),
  );
  await expect(record.locator('.files .file')).toHaveText(['EPUB']);
});

test('files are made smaller after they are added', async ({ person }) => {
  await person.createLibrary(unique('Novels'));
  const forgotten: [string, Buffer][] = [['forgotten.bin', Buffer.alloc(300_000, 7)]];
  await person.addBooks(epub('Emma', 'Jane Austen', 4, '', forgotten));
  await expect(async () => {
    const record = await person.open('Emma');
    const size = record.locator('.files .size');
    const text = (await size.textContent()) ?? '';
    await record.getByRole('button', { name: person.t('close') }).click();
    await expect(record).toBeHidden();
    // The present size only, without the 300 kB that were left out.
    expect(text.replace(/\s/g, ' ').trim()).toMatch(/^\d{1,2}([.,]\d+)? \w+$/);
    expect(text).toContain(person.t('kilobytes'));
  }).toPass({ timeout: 45_000 });

  // It is still the same book.
  const record = await openRead(person, 'Emma', 'Chapter 2');
  await expect(record.locator('.files .size')).toContainText(person.t('kilobytes'));
});

test('a book hidden in another one gets its own page', async ({ person }) => {
  await person.createLibrary(unique('Novels'));
  const hidden = epub('Sanditon', 'Jane Austen').buffer;
  await person.addBooks(epub('Emma', 'Jane Austen', 4, '', [['forgotten.dat', hidden]]));
  await person.menu('manage', 'cleaning');
  const dialog = person.dialog(person.t('cleaning'));
  const files = dialog.locator('.log > li').filter({ hasText: 'forgotten.dat' });
  await expect(files).toHaveCount(1, { timeout: 45_000 });
  await expect(files).toContainText(person.t('clean_epub_taken').split('{')[0].trim());
  await dialog
    .getByLabel(person.t('cleaning_kind'))
    .selectOption({ label: person.t('cleaning_kind_epubs') });
  await files.getByRole('button', { name: person.t('cleaning_open') }).click();
  const record = person.dialog('Sanditon');
  await expect(record.getByRole('heading', { name: 'Sanditon' })).toBeVisible();
  await expect(record).toContainText('SYSTEM:Embedded');
});

test('an owner cleans files again and reads what was decided', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Novels'));
  const forgotten: [string, Buffer][] = [['forgotten.bin', Buffer.alloc(300_000, 7)]];
  await person.addBooks(epub('Emma', 'Jane Austen', 4, '', forgotten), pdf('Persuasion'));
  await person.menu('manage', 'cleaning');
  const dialog = person.dialog(person.t('cleaning'));

  // The log grows by itself.
  const files = dialog.locator('.log > li');
  await expect(files).toHaveCount(1, { timeout: 45_000 });
  await expect(files).toContainText('forgotten.bin');
  await expect(files).toContainText(person.t('clean_removed_unused'));
  await dialog.getByRole('button', { name: person.t('cleaning_all') }).click();
  await expect(dialog.getByText(person.t('cleaning_done'))).toBeVisible({ timeout: 45_000 });
  await expect(files).toHaveCount(2);
  await expect(files.filter({ hasText: 'Emma' })).toContainText(person.t('clean_result_unchanged'));

  await dialog
    .getByLabel(person.t('cleaning_kind'))
    .selectOption({ label: person.t('cleaning_kind_kept') });
  await expect(files).toHaveCount(1);
  await expect(files).toContainText(person.t('clean_result_format'));
  const saved = page.waitForEvent('download');
  await dialog.getByRole('button', { name: person.t('cleaning_download') }).click();
  expect((await saved).suggestedFilename()).toBe(`${person.t('cleaning_log_file')}.txt`);
  await dialog.getByRole('button', { name: person.t('close') }).click();

  // A simulation has a log of its own, and the other one stays.
  await person.menu('manage', 'cleaning');
  await dialog.getByRole('button', { name: person.t('cleaning_simulate') }).click();
  await expect(dialog.getByText(person.t('cleaning_simulation_done'))).toBeVisible({
    timeout: 45_000,
  });
  const shown = dialog.getByRole('combobox', { name: person.t('cleaning_shown'), exact: true });
  await expect(files).toHaveCount(2);
  await expect(files.filter({ hasText: 'Emma' })).toContainText(person.t('clean_result_unchanged'));
  // It stays on screen when it is read again.
  const line = (await files.first().elementHandle())!;
  for (let i = 0; i < 2; i++) {
    await page.waitForResponse((answer) => answer.url().includes('/cleaning/log'));
  }
  await expect(files).toHaveCount(2);
  expect(await line.evaluate((e) => e.isConnected)).toBe(true);
  await shown.selectOption({ label: person.t('cleaning_log') });
  await expect(dialog.getByRole('heading', { name: person.t('cleaning_log') })).toBeVisible();
  await expect(files).toHaveCount(2);
  await dialog.getByRole('button', { name: person.t('close') }).click();

  // From a record, with the log of this book only.
  const record = await person.open('Emma');
  await record.getByRole('button', { name: person.t('cleaning') }).click();
  await expect(files).toHaveCount(1);
  await expect(files).toContainText('Emma');
  await expect(dialog.getByRole('button', { name: person.t('cleaning_book') })).toBeVisible();
  await goThrough(dialog);
  // Only the dialog closes.
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect(record).toBeVisible();
});
