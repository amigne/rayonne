import { comic, epub, pdf } from './books';
import { expect, test, unique } from './fixtures';

test('adding books, editing one and finding it', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Novels'));
  await expect(page.getByText(person.t('no_books'))).toBeVisible();

  await person.addBooks(epub('Dracula', 'Bram Stoker'), pdf('Walden'), comic('Nemo'));
  await expect(person.books).toHaveCount(3);

  const record = await person.open('Walden');
  await record.getByRole('button', { name: person.t('edit_metadata') }).click();
  const form = person.dialog(person.t('edit_metadata'));
  await form.getByLabel(person.t('book_title'), { exact: true }).fill('Life in the Woods');
  await form.getByLabel(person.t('authors'), { exact: true }).fill('Henry David Thoreau');
  await form.getByLabel(person.t('authors'), { exact: true }).press('Enter');
  await form.getByLabel(person.t('tags'), { exact: true }).fill('Nature');
  await form.getByLabel(person.t('tags'), { exact: true }).press('Enter');
  await form.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(form).toBeHidden();
  const changed = person.dialog('Life in the Woods');
  await expect(changed.getByText('Henry David Thoreau')).toBeVisible();
  await expect(changed.getByText('Nature')).toBeVisible();
  await changed.getByRole('button', { name: person.t('close') }).click();
  await expect(changed).toBeHidden();
  await expect(person.books.filter({ hasText: 'Life in the Woods' })).toBeVisible();
  await expect(person.books.filter({ hasText: 'Walden' })).toHaveCount(0);

  const search = page.getByRole('searchbox', { name: person.t('search') });
  const found = page.locator('main ul .title');
  await search.fill('thoreau');
  await expect(found).toHaveText(['Life in the Woods']);
  await search.fill('stoker');
  await expect(found).toHaveText(['Dracula']);
  await search.fill('');
  await expect(person.books).toHaveCount(3);

  await person.menu('add_filter', 'formats');
  const choices = page.getByRole('group', { name: person.t('formats'), exact: true });
  await choices.getByRole('checkbox', { name: 'EPUB' }).check();
  await expect(person.books).toHaveText(['Dracula']);
  await choices.getByRole('checkbox', { name: 'PDF' }).check();
  await expect(person.books).toHaveCount(2);
  await page.keyboard.press('Escape');
  await person.button('clear_filters').click();
  await expect(person.books).toHaveCount(3);
});

test('sharing a library, with the rights of each role', async ({
  person,
  newPerson,
  newAccount,
}) => {
  const library = unique('Shared');
  const account = await newAccount();
  await person.createLibrary(library);
  await person.addBooks(epub('Emma', 'Jane Austen'));

  const member = await newPerson();
  await member.signIn(account);
  await expect(member.page.getByText(member.t('no_libraries'))).toBeVisible();

  await person.share(account.email, 'role_read');
  const again = async (): Promise<void> => {
    await member.signOut();
    await member.signIn(account);
  };
  await again();
  await expect(member.heading(library)).toBeVisible();
  await expect(member.addBook).toHaveCount(0);
  // Anyone can hide a library from their own screen, and that is all.
  await member.button('manage').click();
  await expect(member.page.getByRole('menuitem')).toHaveText([member.t('hidden_hide')]);
  await member.page.keyboard.press('Escape');
  const edit = { name: member.t('edit_metadata') };
  const record = await member.open('Emma');
  await expect(record.getByRole('button', { name: member.t('read') })).toBeVisible();
  await expect(record.getByRole('button', edit)).toHaveCount(0);
  await expect(record.getByRole('button', { name: member.t('move_to_trash') })).toHaveCount(0);
  await record.getByRole('button', { name: member.t('close') }).click();
  await expect(record).toBeHidden();

  // The server refuses too, whatever the interface shows.
  const refused = await member.page.evaluate(async () => {
    const token = localStorage.getItem('rayonne_token');
    const headers = { authorization: `Bearer ${token}`, 'content-type': 'application/json' };
    const { libraries } = await (await fetch('/api/libraries', { headers })).json();
    const members = `/api/libraries/${libraries[0].id}/members`;
    const body = JSON.stringify({ email: 'someone@example.org', role: 'admin' });
    return (await fetch(members, { method: 'POST', headers, body })).status;
  });
  expect(refused).toBe(403);

  const members = person.dialog(person.t('share_library'));
  const line = members.getByRole('listitem').filter({ hasText: account.email });
  const saved = person.page.waitForResponse((answer) => answer.url().includes('/members'));
  await line.getByRole('combobox').selectOption(person.t('role_read_write'));
  expect((await saved).ok()).toBe(true);
  await again();
  await expect(member.addBook).toBeVisible();
  await member.addBooks(epub('Persuasion', 'Jane Austen'));
  await expect(member.books).toHaveCount(2);

  await line.getByRole('button', { name: person.t('remove_access') }).click();
  await line.getByRole('button', { name: person.t('remove_access'), exact: true }).click();
  await expect(line).toHaveCount(0);
  await again();
  await expect(member.page.getByText(member.t('no_libraries'))).toBeVisible();
});
