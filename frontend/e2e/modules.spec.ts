import { randomBytes } from 'node:crypto';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { epub } from './books';
import { administrator, expect, Person, test, unique } from './fixtures';

/** A source module, as someone would write one: see docs/source-modules.md. */
async function startModule(name: string, key: string) {
  const asked: { title: string }[] = [];
  const site = createServer((request, response) => {
    const answer = (status: number, body: object): void => {
      response.writeHead(status, { 'content-type': 'application/json' });
      response.end(JSON.stringify(body));
    };
    if (request.headers.authorization !== `Bearer ${key}`) {
      return answer(401, { error: { code: 'key_refused' } });
    }
    if (request.url === '/v1/source') {
      return answer(200, {
        contract: 1,
        id: name.toLowerCase().replaceAll(' ', '-'),
        name,
        types: ['book'],
        languages: [],
        fields: ['title', 'publisher'],
        may_be_kept: true,
        seconds_between_requests: 0,
        attribution: { text: 'Invented for a test', url: 'https://catalogue.example.org/licence' },
      });
    }
    let text = '';
    request.on('data', (part) => (text += part));
    request.on('end', () => {
      const question = JSON.parse(text) as { title: string };
      asked.push(question);
      const found = {
        url: 'https://catalogue.example.org/books/1',
        title: 'The Lighthouse of Paper',
        publisher: 'Invented Press',
        matched_by: 'title',
      };
      const isKnown = question.title.toLowerCase() === found.title.toLowerCase();
      answer(200, { results: isKnown ? [found] : [] });
    });
  });
  await new Promise<void>((done) => site.listen(0, '127.0.0.1', done));
  const url = `http://127.0.0.1:${(site.address() as AddressInfo).port}`;
  return { url, asked, stop: () => site.close() };
}

test('a source module is added, answers about a book, and is removed', async ({
  page,
  language,
  newPerson,
  newAccount,
}) => {
  const [name, key] = [unique('Catalogue'), randomBytes(16).toString('hex')];
  const module = await startModule(name, key);
  const admin = new Person(page, language);
  await admin.signIn(administrator());
  await admin.administer('sources');
  await admin.button('module_add').click();
  await page.getByLabel(admin.t('module_url')).fill(module.url);
  await admin.button('module_test').click();
  await expect(page.getByText(admin.t('rejected_module_key'))).toBeVisible();
  await page.getByLabel(admin.t('module_key')).fill(key);
  await admin.button('module_test').click();
  await expect(page.getByText(admin.t('module_works'))).toContainText(name);
  const form = page.locator('form', { has: admin.button('module_test') });
  await form.getByRole('button', { name: admin.t('save'), exact: true }).click();
  const line = page.getByRole('listitem').filter({ hasText: name });
  await expect(line).toContainText(module.url);

  const person = await newPerson();
  await person.signIn(await newAccount());
  await person.createLibrary(unique('Modules'));
  await person.addBooks(epub('The Lighthouse of Paper', 'Ada Example'));
  const record = await person.open('The Lighthouse of Paper');
  await record.getByRole('button', { name: person.t('src_complete'), exact: true }).click();
  const dialog = person.dialog(person.t('src_complete'));
  await expect(dialog.getByRole('checkbox', { name })).toBeChecked();
  await dialog.getByRole('button', { name: person.t('src_ask'), exact: true }).click();
  const found = dialog.getByRole('group', { name: person.t('publisher'), exact: true });
  await expect(found).toContainText('Invented Press');
  await expect(found.getByRole('link', { name: 'Invented for a test' })).toBeVisible();
  await found.getByLabel('Invented Press').check();
  await dialog.getByRole('button', { name: `${person.t('src_save')} (1)` }).click();
  await expect(dialog).toHaveCount(0);
  await expect(record.locator('.facts')).toContainText('Invented Press');
  // The question tells nothing of the person or of the library.
  expect(Object.keys(module.asked[0]).sort()).toEqual(
    ['authors', 'isbn', 'language', 'number', 'series', 'title', 'type'].sort(),
  );

  await line.getByRole('button', { name: `${admin.t('module_remove')} ${name}` }).click();
  await line.getByRole('button', { name: admin.t('module_remove'), exact: true }).click();
  await expect(line).toHaveCount(0);
  module.stop();
  // What it gave stays, with its name.
  await person.page.reload();
  const again = await person.open('The Lighthouse of Paper');
  await expect(again.locator('.facts')).toContainText('Invented Press');
  await again.getByText(person.t('origins')).click();
  await expect(again.locator('.origins')).toContainText(name);
  expect(person.refused).toEqual([]);
});
