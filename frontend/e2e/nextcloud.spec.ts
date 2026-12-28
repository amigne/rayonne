import { expect, test, unique } from './fixtures';

// No Nextcloud answers over HTTPS here, so what the server would say about it is
// simulated. The tests of the server follow the exchange with a Nextcloud itself.
test('importing from Nextcloud, with an agreement in another tab', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Novels'));
  let granted = false;
  const sent: unknown[] = [];
  await page
    .context()
    .route('https://cloud.example.org/**', (route) =>
      route.fulfill({ contentType: 'text/html', body: '<h1>Grant access</h1>' }),
    );
  await page.route('**/import/nextcloud', (route) =>
    route.fulfill({ json: { ticket: 't1', login: 'https://cloud.example.org/login/v2/flow/a' } }),
  );
  await page.route('**/import/nextcloud/t1', (route) =>
    route.fulfill({
      json: route.request().method() === 'DELETE' ? { deleted: false } : { granted },
    }),
  );
  const report = { books: 12, new_books: 12, duplicate_books: 0, distinct_authors: 5 };
  const running = {
    id: 'i1',
    mine: true,
    source: 'nextcloud',
    state: 'running',
    problem: null,
    title: 'Emma',
    books: { done: 3, total: 12 },
    bytes: { done: 3e8, total: 12e8 },
    left_seconds: 3600,
    outcome: { imported: 3 },
    problems: 0,
    files: [],
    access: null,
  };
  let last: object | null = null;
  await page.route('**/import', (route) => {
    if (route.request().method() === 'GET') return route.fulfill({ json: { import: last } });
    const body = route.request().postDataJSON();
    sent.push(body);
    if (body.commit) last = running;
    return route.fulfill({
      json: body.commit
        ? { import: last }
        : { report: { ...report, distinct_series: 2, formats: 14 } },
    });
  });

  await page.getByTitle(person.t('import_calibre')).click();
  const dialog = person.dialog(person.t('import_calibre'));
  await dialog.getByLabel(person.t('nextcloud_url')).fill('https://cloud.example.org');
  await dialog.getByLabel(person.t('nextcloud_folder')).fill('/Books');
  const opened = page.waitForEvent('popup');
  await dialog.getByRole('button', { name: person.t('nextcloud_sign_in') }).click();
  const popup = await opened;
  await expect(popup.getByRole('heading', { name: 'Grant access' })).toBeVisible();
  await expect(dialog.getByText(person.t('nextcloud_waiting'))).toBeVisible();
  granted = true;
  await popup.close();

  await dialog.getByRole('button', { name: person.t('confirm_import') }).click();
  await expect(dialog).toBeHidden();
  const status = page.getByRole('region', { name: person.t('import_calibre') });
  await expect(status.getByRole('progressbar')).toHaveAttribute('value', '25');
  // It is there again when the page is.
  await page.reload();
  await expect(status.getByText('Emma')).toBeVisible();
  const outcome = { imported: 12, skipped_duplicates: 0, formats_stored: 14, covers_stored: 12 };
  last = { ...running, state: 'done', title: null, outcome, access: 'left' };
  await expect(status.getByRole('heading')).toHaveText(person.t('import_state_done'));
  await expect(status.getByRole('alert')).toHaveText(person.t('nextcloud_access_left'));
  const nextcloud = { ticket: 't1', remote_path: '/Books' };
  expect(sent).toEqual([
    { nextcloud, commit: false },
    { nextcloud, commit: true },
  ]);
});
