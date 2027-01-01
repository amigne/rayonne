import type { Locator } from '@playwright/test';
import { comic, epub, pdf } from './books';
import { expect, test } from './fixtures';
import { KNOWN } from './server';

test('a new book is completed, checked and confirmed', async ({ person, page }) => {
  await person.createLibrary('Completed');
  await person.menu('manage', 'completion');
  const settings = person.dialog(person.t('completion'));
  const enabled = settings.getByLabel(person.t('completion_enabled'));
  await expect(enabled).not.toBeChecked();
  await enabled.click();
  await expect(enabled).toBeChecked();
  // The dialog stays until the server has answered.
  await expect(enabled).toBeEnabled();
  await page.keyboard.press('Escape');

  await person.addBooks(epub(KNOWN.title, KNOWN.author), epub('Nobody Knows', 'Bob'));
  // This happens in the background.
  const filter = page.getByRole('button', { name: `${person.t('to_check')} (2)` });
  await expect(async () => {
    await page.reload();
    await expect(filter).toBeVisible({ timeout: 2000 });
  }).toPass({ timeout: 60_000 });
  await expect(page.locator('.booklist .card .check')).toHaveCount(2);
  await filter.click();
  await expect(person.books).toHaveCount(2);

  const record = await person.open(KNOWN.title);
  await expect(record.getByText(person.t('check_reason_edition')).first()).toBeVisible();
  await expect(record.locator('.facts')).toContainText(KNOWN.publisher);
  const publisher = record.getByRole('group', { name: person.t('publisher'), exact: true });
  await publisher.getByLabel(person.t('check_other')).check();
  await publisher.getByRole('textbox').fill('Another Press');
  await record.getByRole('button', { name: person.t('check_confirm_next'), exact: true }).click();

  const next = person.dialog('Nobody Knows');
  await expect(next.getByText(person.t('check_reason_not_found'))).toBeVisible();
  await next.getByRole('button', { name: person.t('check_confirm'), exact: true }).click();
  await expect(next.getByText(person.t('check_reason_not_found'))).toBeHidden();
  await page.keyboard.press('Escape');
  await expect(page.getByText(person.t('no_match'))).toBeVisible();
  await page.getByRole('button', { name: person.t('clear_filters') }).click();
  await expect(person.books).toHaveCount(2);

  const again = await person.open(KNOWN.title);
  await expect(again.locator('.facts')).toContainText('Another Press');
  await again.getByText(person.t('origins')).click();
  await expect(again.locator('.origins')).toContainText('Bibliothèque nationale de France');
  await again.getByRole('button', { name: person.t('completion_undo'), exact: true }).click();
  await expect(
    again.getByRole('button', { name: person.t('completion_undo'), exact: true }),
  ).toBeHidden();
  // What someone wrote stays.
  await expect(again.locator('.facts')).toContainText('Another Press');
  expect(person.refused).toEqual([]);
});

test('the AI can be left out, and its choices are shown', async ({ person, page }) => {
  // There is no AI here: this stands in for what the server says of one.
  let enabled = true;
  let unknown = false;
  await page.route('**/api/libraries/*/completion', async (route) => {
    if (route.request().method() === 'PUT') {
      const change = route.request().postDataJSON() as { ai?: boolean; unknown?: boolean };
      enabled = change.ai ?? enabled;
      unknown = change.unknown ?? unknown;
      return route.fulfill({ json: { enabled: true, ai: enabled, unknown } });
    }
    const response = await route.fetch();
    const ai = { model: 'small', server: 'ai.example.org', tokens: 2000, dollars: 0.5 };
    const json = (await response.json()) as object;
    const state = { ...ai, enabled, unknown, measured: true, left: 10 };
    return route.fulfill({ json: { ...json, ai: state } });
  });
  await page.route('**/api/books/*', async (route) => {
    const response = await route.fetch();
    const json = (await response.json()) as {
      comments: string;
      completion: { origins: object; doubts: object[] };
    };
    json.comments = 'About someone.';
    json.completion.doubts = [{ field: 'comments', reason: 'ai_alone', choices: [] }];
    json.completion.origins = {
      comments: {
        origin: 'ai_alone',
        sources: [],
        at: '2026-12-26T10:00:00Z',
        confirmed: false,
        among: null,
      },
      publisher: {
        origin: 'source',
        sources: ['dnb'],
        at: '2026-12-26T10:00:00Z',
        confirmed: false,
        among: [
          { value: 'Gallimard', sources: ['bnf'] },
          { value: 'Folio', sources: ['dnb'] },
        ],
      },
    };
    return route.fulfill({ response, json });
  });
  await person.createLibrary('Chosen');
  await person.addBooks(epub('Nobody Knows', 'Bob'));

  await person.menu('manage', 'completion');
  const settings = person.dialog(person.t('completion'));
  const choice = settings.getByLabel(person.t('completion_ai'));
  await expect(choice).toBeChecked();
  await expect(settings).toContainText('small (ai.example.org)');
  await expect(settings).toContainText(person.t('completion_cost'));
  // Books that no source knows are only described if someone wants it.
  const alone = settings.getByLabel(person.t('completion_unknown'));
  await expect(alone).not.toBeChecked();
  await alone.click();
  await expect(alone).toBeChecked();
  await expect(choice).toBeEnabled();
  await choice.click();
  await expect(choice).not.toBeChecked();
  await expect(alone).toBeHidden();
  await expect(settings).not.toContainText(person.t('completion_cost'));
  await expect(choice).toBeEnabled();
  await page.keyboard.press('Escape');

  const record = await person.open('Nobody Knows');
  await record.getByText(person.t('origins')).click();
  const origins = record.locator('.origins');
  await expect(origins).toContainText(person.t('origin_chosen_by_ai'));
  await expect(origins).toContainText('Gallimard – Bibliothèque nationale de France');
  await expect(origins).toContainText('Folio – ');
  await expect(origins).toContainText(person.t('origin_ai_alone'));
  await expect(record.locator('.by-ai')).toHaveText(
    person.t('written_by_ai') + person.t('written_by_ai_check'),
  );
  const doubt = record.getByRole('group', { name: person.t('comments'), exact: true });
  await expect(doubt).toContainText(person.t('check_reason_ai_alone'));
  await expect(doubt.getByLabel('About someone.')).toBeChecked();
  await expect(doubt.getByLabel(person.t('src_empty'))).not.toBeChecked();
  expect(person.refused).toEqual([]);
});

test('values under a licence are named with it', async ({ person, page }) => {
  const url = 'https://www.comics.org/issue/1/';
  await page.route('**/api/books/*', async (route) => {
    const response = await route.fetch();
    const json = (await response.json()) as { completion: { origins: object; pages: object } };
    const origin = { origin: 'source', at: '2026-12-26T10:00:00Z', confirmed: false, among: null };
    json.completion.origins = { series: { ...origin, sources: ['grand_comics'] } };
    json.completion.pages = { grand_comics: url };
    return route.fulfill({ response, json });
  });
  await person.createLibrary('Licensed');
  await person.addBooks(comic('Blacksad', 1));

  const record = await person.open('Blacksad');
  await record.getByText(person.t('origins')).click();
  const origins = record.locator('.origins');
  const source = origins.getByRole('link', { name: 'Grand Comics Database' }).first();
  await expect(source).toHaveAttribute('href', url);
  await expect(origins.getByRole('link', { name: 'CC BY-SA 4.0' }).first()).toBeVisible();
  expect(person.refused).toEqual([]);
});

test('a book without a cover has one made from its title', async ({ person, page }) => {
  await person.createLibrary('Made');
  const long =
    'Vingt mille lieues sous les mers et autres voyages extraordinaires racontés aux enfants';
  await person.addBooks(epub(long, 'Jules Verne'), epub('Жизнь и судьба', 'Василий Гроссман'));
  const covers = page.locator('.booklist .card .made');
  await expect(covers).toHaveCount(2);
  for (const cover of await covers.all()) {
    // Nothing is cut.
    const fits = await cover
      .locator('.name')
      .evaluate((title) => title.scrollHeight <= title.clientHeight + 2);
    expect(fits).toBe(true);
  }
  const record = await person.open('Жизнь И Судьба');
  await expect(record.locator('.made')).toContainText('Василий Гроссман');
  await expect(record.getByText(person.t('cover_made'))).toBeVisible();
  await expect(record.getByRole('button', { name: person.t('cover_previous') })).toBeHidden();
  expect(person.refused).toEqual([]);
});

test('issues of a magazine are recognised', async ({ person, page }) => {
  await person.createLibrary('Periodicals');
  await person.menu('manage', 'completion');
  const enabled = person.dialog(person.t('completion')).getByLabel(person.t('completion_enabled'));
  await enabled.click();
  await expect(enabled).toBeChecked();
  // The dialog stays until the server has answered.
  await expect(enabled).toBeEnabled();
  await page.keyboard.press('Escape');

  /** Waits for what happens in the background. */
  const wait = (sign: Locator) =>
    expect(async () => {
      await page.reload();
      await expect(sign).toBeVisible({ timeout: 2000 });
    }).toPass({ timeout: 60_000 });
  const mark = page.getByRole('button', { name: `${person.t('to_check')} (1)` });
  const record = page.getByRole('dialog').first();
  const confirm = record.getByRole('button', { name: person.t('check_confirm'), exact: true });

  // A date alone is not enough.
  await person.addBooks(pdf('Le Phare 2026-12-19'));
  await wait(mark);
  await person.books.first().click();
  await expect(record.getByText(person.t('check_reason_periodical'))).toBeVisible();
  const type = record.getByRole('group', { name: person.t('type'), exact: true });
  await type.getByLabel(person.t('type_magazine')).check();
  await expect(record.getByText(person.t('check_type_changes'))).toBeVisible();
  await confirm.click();
  await expect(record.getByText(person.t('check_type_changes'))).toBeHidden();
  await page.keyboard.press('Escape');

  // No catalogue knows it.
  await wait(mark);
  await person.books.first().click();
  await expect(record.getByText(person.t('check_reason_issue_not_found'))).toBeVisible();
  await expect(record.locator('.facts')).toContainText('Le Phare');
  await expect(record.locator('.facts')).toContainText('19');
  await confirm.click();
  await expect(record.getByText(person.t('check_reason_issue_not_found'))).toBeHidden();
  await page.keyboard.press('Escape');

  // The next one is known: there is nothing left to check.
  await person.addBooks(pdf('Le Phare 2026-12-26'));
  await wait(person.books.filter({ hasText: /26/ }).filter({ hasNotText: '2026-12-26' }));
  await expect(person.books).toHaveCount(2);
  await expect(mark).toBeHidden();
  expect(person.refused).toEqual([]);
});
