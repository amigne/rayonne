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

test('an error is in the language of the interface', async ({ page, language }) => {
  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.menu('account', 'admin');
  const form = page.locator('form', { has: admin.button('send_invite') });
  await form.getByPlaceholder(admin.t('account_email')).fill(administrator().email);
  await admin.button('send_invite').click();
  await expect(page.getByText(admin.t('rejected_email_taken'))).toBeVisible();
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

test('deactivating and deleting an account', async ({ page, language, newPerson, newAccount }) => {
  const account = await newAccount();
  const owner = await newPerson();
  await owner.signIn(account);
  const library = `Library ${account.email}`;
  await owner.createLibrary(library);
  const reader = await newAccount();
  await owner.share(reader.email, 'role_read');

  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.menu('account', 'admin');
  const row = page.getByRole('row').filter({ hasText: account.email });
  const edit = admin.dialog(admin.t('account_edit'));
  const button = (key: string) => edit.getByRole('button', { name: admin.t(key) });

  await row.getByRole('button').click();
  await button('account_deactivate').click();
  await expect(row).toContainText(admin.t('account_off'));
  await owner.page.reload();
  await expect(owner.page.getByLabel(owner.t('password', 'fr'))).toBeVisible();
  await owner.fillSignIn(account);
  const refused = owner.t('rejected_account_deactivated', 'fr');
  await expect(owner.page.getByText(refused)).toBeVisible();

  await row.getByRole('button').click();
  await button('account_activate').click();
  await expect(row).not.toContainText(admin.t('account_off'));

  await row.getByRole('button').click();
  await button('account_delete').click();
  const deletion = admin.dialog(admin.t('account_delete'));
  await expect(deletion.getByText(library)).toBeVisible();
  await expect(deletion.getByText(reader.email)).toBeVisible();
  await deletion.getByRole('button', { name: admin.t('account_delete'), exact: true }).click();
  await expect(row).toHaveCount(0);
});
