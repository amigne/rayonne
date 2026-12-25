import {
  administrator,
  expect,
  newEmail,
  newPassword,
  Person,
  test,
  type Account,
} from './fixtures';

test('signing in and out', async ({ page, language, newAccount }) => {
  const account = await newAccount();
  const person = new Person(page, language);
  await page.goto('/');

  await person.fillSignIn({ ...account, password: newPassword() });
  // Before signing in, the interface is in French.
  await expect(page.locator('.error')).toHaveText(person.t('rejected_wrong_credentials', 'fr'));
  await expect(page.getByRole('heading', { name: person.t('libraries') })).toBeHidden();

  await person.fillSignIn(account);
  await person.chooseLanguage();
  await expect(person.heading(person.t('libraries'))).toBeVisible();
  await expect(page.getByText(person.t('no_libraries'))).toBeVisible();

  await person.menu('account', 'sign_out');
  await expect(person.button('sign_in')).toBeVisible();
  // Nothing of the session is left in the browser.
  await page.reload();
  await expect(page.getByLabel(person.t('password', 'fr'))).toBeVisible();
});

test('inviting someone, who creates an account', async ({ page, language, newPerson }) => {
  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.menu('account', 'admin');

  const invited: Account = { email: newEmail(), password: newPassword() };
  const form = page.locator('form', { has: admin.button('send_invite') });
  await form.getByPlaceholder(admin.t('account_email')).fill(invited.email);
  await admin.button('send_invite').click();
  const link = await page.getByText(admin.t('invite_sent')).locator('code').innerText();

  const guest = await newPerson();
  await guest.page.goto(link);
  await expect(guest.page.getByText(invited.email)).toBeVisible();
  await guest.page.getByLabel(guest.t('your_name', 'fr')).fill('Ada');
  await guest.page.getByLabel(guest.t('password', 'fr'), { exact: true }).fill(invited.password);
  await guest.page.getByLabel(guest.t('password_confirm', 'fr')).fill(invited.password);
  await guest.page.getByRole('button', { name: guest.t('create_account', 'fr') }).click();
  await expect(guest.page.getByText(guest.t('account_ready', 'fr'))).toBeVisible();
  await guest.page.getByRole('button', { name: guest.t('sign_in', 'fr') }).click();

  await guest.fillSignIn(invited);
  await guest.chooseLanguage();
  await expect(guest.page.getByText(guest.t('no_libraries'))).toBeVisible();
  // Someone who is invited does not manage the server.
  await guest.button('account').click();
  await expect(guest.page.getByRole('menuitem', { name: guest.t('sign_out') })).toBeVisible();
  await expect(guest.page.getByRole('menuitem', { name: guest.t('admin') })).toHaveCount(0);

  // The link only works once.
  const other = await newPerson();
  await other.page.goto(link);
  await expect(other.page.getByText(other.t('invitation_invalid', 'fr'))).toBeVisible();
});
