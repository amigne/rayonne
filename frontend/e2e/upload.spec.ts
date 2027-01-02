import { randomBytes } from 'node:crypto';
import { comic, epub } from './books';
import { expect, test, unique } from './fixtures';

// What is sent of a file, on a slow connection, and when it is cut.
test('the line of a file fills as it is sent', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Slow'));
  const big = epub('Big', 'Ada Reader', 1, '', [['noise.bin', randomBytes(3 << 20)]]);

  const network = await page.context().newCDPSession(page);
  await network.send('Network.enable');
  await network.send('Network.emulateNetworkConditions', {
    offline: false,
    latency: 0,
    downloadThroughput: -1,
    uploadThroughput: 1 << 20,
  });

  await person.addBook.click();
  const dialog = person.dialog(person.t('add_book'));
  const lines = dialog.getByRole('listitem');
  // All that the bar shows.
  await page.evaluate(() => {
    const seen: [number, string][] = [];
    Object.assign(window, { seen });
    new MutationObserver(() => {
      const bar = document.querySelector('[role=progressbar]');
      const value = bar?.getAttribute('aria-valuenow');
      if (value) seen.push([Number(value), bar!.parentElement!.textContent!]);
    }).observe(document.body, { subtree: true, childList: true, attributes: true });
  });
  await dialog.locator('input[type=file]').setInputFiles([big, comic('Small')]);
  await expect(lines.first().getByRole('progressbar')).toBeVisible();
  await expect(dialog.getByRole('progressbar')).toHaveCount(1);
  await expect(lines.nth(1)).toContainText(person.t('upload_waiting'));
  await expect(dialog.getByText(person.t('upload_ok'))).toHaveCount(2);
  await expect(dialog.getByRole('progressbar')).toHaveCount(0);

  const seen = await page.evaluate(() => (window as never as { seen: [number, string][] }).seen);
  const first = seen.filter(([, text]) => text.includes(big.name));
  const values = first.map(([value]) => value);
  expect(values).toEqual([...values].sort((a, b) => a - b));
  expect(new Set(values).size).toBeGreaterThan(5);
  // Full, it does not say that the file is still being sent.
  const sending = person.t('uploading').replace('…', '');
  for (const [value, text] of first) expect(text.includes(sending)).toBe(value < 100);

  // The connection is cut: the file says so, and does not stay filled.
  await page.route('**/api/libraries/*/books', (route) =>
    route.request().method() === 'POST' ? route.abort('connectionreset') : route.continue(),
  );
  await dialog.locator('input[type=file]').setInputFiles([comic('Cut')]);
  await expect(dialog.getByText(person.t('error_network'))).toBeVisible();
  await expect(dialog.getByRole('progressbar')).toHaveCount(0);
});
