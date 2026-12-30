import { readFileSync } from 'node:fs';
import { scan } from './books';
import { expect, test } from './fixtures';

test('a scanned book is read by the server', async ({ person, page }) => {
  // It waits for the background work several times.
  test.slow();
  await person.createLibrary('Scans');
  await person.addBooks(scan('Le registre du phare'));
  const search = page.getByRole('searchbox', { name: person.t('search') });
  await expect(async () => {
    await page.reload();
    await search.fill('vagues');
    await expect(page.getByText('hauteur des vagues')).toBeVisible({ timeout: 3000 });
  }).toPass({ timeout: 60_000 });
  await search.fill('');

  // The record warns of mistakes.
  await person.books.first().click();
  const record = page.getByRole('dialog').first();
  const [warning] = person.t('scan_recognised').split(' (');
  await expect(record.getByText(warning!)).toBeVisible();
  // The text of a clean page is as good: it stays.
  await record.getByRole('button', { name: person.t('scan_second') }).click();
  const [waiting] = person.t('scan_second_waiting').split('{count}');
  await expect(record.getByText(waiting!)).toBeVisible();
  await expect(record.getByText(waiting!)).toBeHidden({ timeout: 60_000 });
  await expect(record.getByText(warning!)).toBeVisible();

  // Its text can be selected in another file.
  await record.getByRole('button', { name: person.t('scan_copy'), exact: true }).click();
  const ready = record.getByRole('button', { name: person.t('scan_copy_download') });
  await expect(ready).toBeVisible({ timeout: 60_000 });
  const started = page.waitForEvent('download');
  await ready.click();
  const file = await started;
  expect(file.suggestedFilename()).toContain(person.t('scan_copy_name'));
  expect(readFileSync(await file.path(), 'latin1')).toContain('RayonneInvisible');
  await page.keyboard.press('Escape');
  await person.menu('manage', 'export');
  const exporting = person.dialog(person.t('export_calibre'));
  await expect(exporting.getByLabel(person.t('export_with_text'))).not.toBeChecked();
  await page.keyboard.press('Escape');

  // It can be turned off, then asked for.
  await person.menu('manage', 'scans');
  const dialog = person.dialog(person.t('scans'));
  const enabled = dialog.getByLabel(person.t('scans_enabled'));
  await expect(enabled).toBeChecked();
  await enabled.click();
  await expect(enabled).not.toBeChecked();
  // The dialog stays until the server has answered.
  await expect(enabled).toBeEnabled();
  await page.keyboard.press('Escape');
  await person.addBooks(scan('Un autre registre'));
  const other = person.books.filter({ hasText: 'Un autre registre' });
  const start = record.getByRole('button', { name: person.t('scan_start') });
  await expect(async () => {
    await page.keyboard.press('Escape');
    await other.click();
    await expect(start).toBeVisible({ timeout: 2000 });
  }).toPass({ timeout: 60_000 });
  await start.click();
  await expect(record.getByText(warning!)).toBeVisible({ timeout: 60_000 });
  expect(person.refused).toEqual([]);
});
