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
  await expect(page.locator('.error')).toHaveText(person.t('rejected_wrong_credentials'));
  await expect(page.getByRole('heading', { name: person.t('libraries') })).toBeHidden();

  await person.fillSignIn(account);
  await expect(person.heading(person.t('libraries'))).toBeVisible();
  await expect(page.getByText(person.t('no_libraries'))).toBeVisible();

  await person.signOut();
  await expect(person.button('sign_in')).toBeVisible();
  // Nothing of the session is left in the browser.
  await page.reload();
  await expect(page.getByLabel(person.t('password'))).toBeVisible();
});

test('the language is that of the browser, until another one is chosen', async ({
  page,
  language,
  newAccount,
}) => {
  const person = new Person(page, language);
  await person.signIn(await newAccount());
  const root = page.locator('html');
  await expect(root).toHaveAttribute('lang', language);
  const other = language === 'fr' ? 'en' : 'fr';
  await person.chooseLanguage(other);
  await expect(root).toHaveAttribute('lang', other);
  await page.reload();
  await expect(person.heading(person.t('libraries'))).toBeVisible();
  await person.signOut();
  await page.reload();
  await expect(person.button('sign_in')).toBeVisible();
});

test('an error is in the language of the interface', async ({ page, language }) => {
  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.administer('invitations');
  const form = page.locator('form', { has: admin.button('send_invite') });
  await form.getByPlaceholder(admin.t('account_email')).fill(administrator().email);
  await admin.button('send_invite').click();
  await expect(page.getByText(admin.t('rejected_email_taken'))).toBeVisible();
});

test('inviting someone, who creates an account', async ({ page, language, newPerson }) => {
  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.administer('invitations');

  const invited: Account = { email: newEmail(), password: newPassword() };
  const form = page.locator('form', { has: admin.button('send_invite') });
  await form.getByPlaceholder(admin.t('account_email')).fill(invited.email);
  await admin.button('send_invite').click();
  const link = await page.getByText(admin.t('invite_not_sent')).locator('code').innerText();

  const guest = await newPerson();
  await guest.page.goto(link);
  await expect(guest.page.getByText(invited.email)).toBeVisible();
  await guest.page.getByLabel(guest.t('your_name')).fill('Ada');
  await guest.page.getByLabel(guest.t('password'), { exact: true }).fill(invited.password);
  await guest.page.getByLabel(guest.t('password_confirm')).fill(invited.password);
  await guest.page.getByRole('button', { name: guest.t('create_account') }).click();
  await expect(guest.page.getByText(guest.t('account_ready'))).toBeVisible();
  await guest.page.getByRole('button', { name: guest.t('sign_in') }).click();

  await guest.fillSignIn(invited);
  await expect(guest.page.getByText(guest.t('no_libraries'))).toBeVisible();
  // Someone who is invited does not manage the server.
  await guest.button('account').click();
  await expect(guest.page.getByRole('menuitem', { name: guest.t('sign_out') })).toBeVisible();
  await expect(guest.page.getByRole('menuitem', { name: guest.t('admin') })).toHaveCount(0);

  // The link only works once.
  const other = await newPerson();
  await other.page.goto(link);
  await expect(other.page.getByText(other.t('invitation_invalid'))).toBeVisible();
});

test('an invitation that waits can be cancelled', async ({ page, language, newPerson }) => {
  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.administer('invitations');
  const email = newEmail();
  const form = page.locator('form', { has: admin.button('send_invite') });
  await form.getByPlaceholder(admin.t('account_email')).fill(email);
  await admin.button('send_invite').click();
  const link = await page.getByText(admin.t('invite_not_sent')).locator('code').innerText();

  // The link will not be shown again.
  await page.getByRole('tab', { name: admin.t('tab_accounts'), exact: true }).click();
  await admin.button('secret_shown_close').click();
  const waiting = page
    .getByRole('list', { name: admin.t('waiting_invitations') })
    .getByRole('listitem')
    .filter({ hasText: email });
  await expect(waiting).toContainText(administrator().email);
  await expect(waiting).toContainText(admin.t('invited_nothing'));
  const cancel = waiting.getByRole('button');

  // Not without a question.
  await cancel.click();
  const dialog = admin.dialog(admin.t('invitation_cancel'));
  await expect(dialog).toContainText(email);
  await dialog.getByRole('button', { name: admin.t('invitation_keep') }).click();
  await expect(dialog).toHaveCount(0);
  await expect(waiting).toHaveCount(1);

  await cancel.click();
  await dialog.getByRole('button', { name: admin.t('invitation_cancel') }).click();
  await expect(waiting).toHaveCount(0);
  await expect(dialog).toHaveCount(0);

  const guest = await newPerson();
  await guest.page.goto(link);
  await expect(guest.page.getByText(guest.t('invitation_invalid'))).toBeVisible();
});

test('changing a password, then forgetting it', async ({
  page,
  language,
  newPerson,
  newAccount,
}) => {
  const account = await newAccount();
  const [here, there] = [await newPerson(), await newPerson()];
  for (const person of [here, there]) await person.signIn(account);

  await here.menu('account', 'preferences');
  const preferences = here.dialog(here.t('preferences'));
  await preferences.getByRole('button', { name: here.t('password_change') }).click();
  const second = newPassword();
  await preferences.getByLabel(here.t('password_current')).fill(account.password);
  await preferences.getByLabel(here.t('password_new')).fill(second);
  await preferences.getByLabel(here.t('password_confirm')).fill(second);
  await preferences
    .getByRole('button', { name: here.t('save') })
    .last()
    .click();
  await expect(preferences.getByText(here.t('password_changed'))).toBeVisible();
  await there.page.reload();
  await expect(there.button('sign_in')).toBeVisible();

  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.administer('accounts');
  await page.getByRole('row').filter({ hasText: account.email }).getByRole('button').click();
  const edit = admin.dialog(admin.t('account_edit'));
  await edit.getByRole('button', { name: admin.t('password_link') }).click();
  const link = await edit.locator('code').innerText();

  // Also where someone is signed in.
  await here.page.goto(link);
  await expect(here.page.getByText(account.email)).toBeVisible();
  const third = newPassword();
  await here.page.getByLabel(here.t('password_new')).fill(third);
  await here.page.getByLabel(here.t('password_confirm')).fill(third);
  await here.button('save').click();
  await expect(here.page.getByText(here.t('password_chosen'))).toBeVisible();
  await here.button('sign_in').click();
  await here.fillSignIn({ ...account, password: third });
  await expect(here.heading(here.t('libraries'))).toBeVisible();

  await there.page.goto(link);
  await expect(there.page.getByText(there.t('rejected_link_over'))).toBeVisible();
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
  await admin.administer('accounts');
  const row = page.getByRole('row').filter({ hasText: account.email });
  const edit = admin.dialog(admin.t('account_edit'));
  const button = (key: string) => edit.getByRole('button', { name: admin.t(key) });

  await row.getByRole('button').click();
  await button('account_deactivate').click();
  // Nobody else can manage this library.
  const deactivation = admin.dialog(admin.t('account_deactivate'));
  await expect(deactivation.getByText(library)).toBeVisible();
  await deactivation.getByRole('button', { name: admin.t('account_deactivate') }).click();
  await expect(row).toContainText(admin.t('account_off'));
  await owner.page.reload();
  await expect(owner.page.getByLabel(owner.t('password'))).toBeVisible();
  await owner.fillSignIn(account);
  const refused = owner.t('rejected_account_deactivated');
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
