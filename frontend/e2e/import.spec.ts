import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import { epub, pdf } from './books';
import { expect, test, unique } from './fixtures';

test('a library that was exported is imported in the background', async ({ person }, info) => {
  const { page } = person;
  const exported = unique('Exported');
  await person.createLibrary(exported);
  await person.addBooks(epub('Emma', 'Jane Austen'), epub('Dracula', 'Bram Stoker'), pdf('Walden'));
  await expect(person.books).toHaveCount(3);
  await person.menu('manage', 'export');
  const exporting = person.dialog(person.t('export_calibre'));
  const started = page.waitForEvent('download');
  await exporting.getByRole('button', { name: person.t('export_download') }).click();
  const archive = info.outputPath('library.zip');
  await (await started).saveAs(archive);
  await exporting
    .getByRole('button', { name: person.t('close') })
    .first()
    .click();
  const folder = unique('library').replace(' ', '-');
  execFileSync('unzip', ['-q', archive, '-d', join(process.env.E2E_CALIBRE_DIR!, folder)]);

  const imported = unique('Imported');
  await person.createLibrary(imported);
  await expect(page.getByText(person.t('no_books'))).toBeVisible();
  await page.getByTitle(person.t('import_calibre')).click();
  const dialog = person.dialog(person.t('import_calibre'));
  await dialog.getByRole('tab', { name: person.t('import_source_path') }).click();
  await dialog.getByLabel(person.t('calibre_path')).fill(`${folder}/${exported}`);
  await dialog.getByRole('button', { name: person.t('analyze') }).click();
  await dialog.getByRole('button', { name: person.t('confirm_import') }).click();
  await expect(dialog).toBeHidden();

  // The page only shows what the server does.
  const open = async () => {
    await page.reload();
    await person.openSidebar();
    await page.getByRole('button', { name: imported, exact: true }).click();
  };
  await open();
  const status = page.getByRole('region', { name: person.t('import_calibre') });
  await expect(status.getByRole('heading')).toHaveText(person.t('import_state_done'));
  await expect(person.books).toHaveCount(3);
  await status.getByRole('button', { name: person.t('close') }).click();
  await expect(status).toBeHidden();
  await open();
  await expect(person.books).toHaveCount(3);
  await expect(status).toBeHidden();
  expect(person.refused).toEqual([]);
});
