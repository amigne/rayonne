import type { Page } from '@playwright/test';
import { administrator, expect, Person, test, unique } from './fixtures';

const tab = (person: Person, name: string) =>
  person.page.getByRole('tab', { name: person.t(`tab_${name}`), exact: true });
const panel = (page: Page) => page.getByRole('tabpanel');

async function administration(page: Page, language: 'fr' | 'en'): Promise<Person> {
  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.menu('account', 'admin');
  return admin;
}

test('the administration shows one tab at a time', async ({ page, language }) => {
  const admin = await administration(page, language);
  await expect(page.getByRole('tab')).toHaveCount(10);
  // The server of the tests has no recovery key.
  await expect(page.getByRole('note')).toHaveText(admin.t('no_recovery_key'));
  await expect(page.getByRole('tablist')).toHaveCount(3);
  await expect(page.getByRole('tablist', { name: admin.t('section_system') })).toBeVisible();

  const titles: [string, string][] = [
    ['accounts', 'admin_accounts'],
    ['invitations', 'invitations'],
    ['registration', 'registration'],
    ['sources', 'src_settings'],
    ['shops', 'shops'],
    ['absent', 'absent_settings'],
    ['ai', 'ai_settings'],
    ['assistants', 'mcp'],
    ['email', 'smtp_settings'],
    ['audit', 'audit'],
  ];
  for (const [name, title] of titles) {
    await tab(admin, name).click();
    await expect(tab(admin, name)).toHaveAttribute('aria-selected', 'true');
    await expect(page.locator('[role=tab][aria-selected=true]')).toHaveCount(1);
    const heading = panel(page).getByRole('heading').first();
    await expect(heading).toHaveText(admin.t(title));
    await expect(panel(page).getByRole('alert')).toHaveCount(0);
  }

  // The list stays in sight, and nothing is wider than the page.
  await expect(panel(page).locator('li').first()).toBeVisible();
  await page.evaluate(() => window.scrollTo(0, document.documentElement.scrollHeight));
  await expect(tab(admin, 'audit')).toBeInViewport({ ratio: 0.9 });
  const { scrollWidth, clientWidth } = await page.evaluate(() => document.documentElement);
  expect(scrollWidth).toBe(clientWidth);

  // Also once the window is as narrow as a phone.
  const size = page.viewportSize()!;
  await page.setViewportSize({ width: 400, height: 800 });
  await expect(tab(admin, 'audit')).toBeInViewport({ ratio: 0.9 });
  await page.setViewportSize(size);

  // The same tab after a reload, but not once the page was left.
  await page.reload();
  await expect(tab(admin, 'audit').or(page.getByRole('tab').last())).toHaveAttribute(
    'aria-selected',
    'true',
  );
  await page.locator('.head button').click();
  await expect(page.getByRole('tab')).toHaveCount(0);
  expect(new URL(page.url()).hash).toBe('');
});

test('the tabs work with the keyboard', async ({ page, language }) => {
  const admin = await administration(page, language);
  await tab(admin, 'accounts').focus();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('ArrowDown');
  await expect(tab(admin, 'sources')).toBeFocused();
  await expect(tab(admin, 'accounts')).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Enter');
  await expect(tab(admin, 'sources')).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('End');
  await expect(tab(admin, 'audit')).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(tab(admin, 'accounts')).toBeFocused();
});

test('changes that are not saved are not lost without a warning', async ({ page, language }) => {
  const admin = await administration(page, language);
  await tab(admin, 'email').click();
  const host = page.getByLabel(admin.t('smtp_host'));
  await host.fill('mail.example.org');

  const warning = admin.dialog(admin.t('unsaved'));
  const answer = (key: string) => warning.getByRole('button', { name: admin.t(key), exact: true });
  await tab(admin, 'ai').click();
  await answer('unsaved_stay').click();
  await expect(host).toHaveValue('mail.example.org');
  await page.locator('.brand').click();
  await answer('unsaved_stay').click();
  await expect(host).toHaveValue('mail.example.org');

  await tab(admin, 'ai').click();
  await answer('unsaved_discard').click();
  await expect(tab(admin, 'ai')).toHaveAttribute('aria-selected', 'true');
  await tab(admin, 'email').click();
  await expect(host).toHaveValue('');

  // Back to what it was: there is nothing to lose.
  await host.fill('x');
  await host.fill('');
  await tab(admin, 'accounts').click();
  await expect(warning).toHaveCount(0);
  await expect(tab(admin, 'accounts')).toHaveAttribute('aria-selected', 'true');
});

test('the libraries of others are not those of the server administrator', async ({
  person,
  newPerson,
}) => {
  const library = unique('Private');
  await person.createLibrary(library);
  // The address of the page does nothing for someone else.
  await person.page.goto('/#admin/access');
  await person.page.reload();
  await expect(person.heading(library)).toBeVisible();
  await expect(person.page.getByRole('tab')).toHaveCount(0);

  const admin = await newPerson();
  await admin.signIn(administrator());
  await admin.openSidebar();
  await expect(admin.button('new_library')).toBeVisible();
  await expect(admin.page.getByText(library)).toHaveCount(0);

  await admin.page.goto('/#admin/access');
  await admin.page.reload();
  await expect(tab(admin, 'accounts')).toHaveAttribute('aria-selected', 'true');
  await tab(admin, 'invitations').click();
  await expect(admin.page.getByText(admin.t('invite_libraries_hint'))).toBeVisible();
  const choices = admin.page.getByRole('combobox', { name: admin.t('libraries') });
  await expect(choices.getByRole('option', { name: library })).toHaveCount(0);
});
