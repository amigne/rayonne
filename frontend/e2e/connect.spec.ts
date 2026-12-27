import { createHash, randomBytes } from 'node:crypto';
import type { APIRequestContext, Page } from '@playwright/test';
import { assistant } from './assistants';
import { expect, test, unique } from './fixtures';

/** What the assistant opens in the browser, and what it keeps to use the answer. */
function connection(server: string) {
  const verifier = randomBytes(32).toString('base64url');
  const asked = new URLSearchParams({
    client_id: assistant.id,
    redirect_uri: assistant.back,
    response_type: 'code',
    code_challenge: createHash('sha256').update(verifier).digest('base64url'),
    code_challenge_method: 'S256',
    resource: `${server}/api/mcp`,
    scope: 'catalogue trash',
    state: 'kept',
  });
  return { page: `/oauth/authorize?${asked}`, verifier };
}

/** The site of the assistant, that gets the answer. */
async function answer(page: Page, act: () => Promise<void>): Promise<URLSearchParams> {
  await page.route(`${assistant.back}?**`, (route) => route.fulfill({ body: 'Back' }));
  await act();
  await page.waitForURL(`${assistant.back}?**`);
  return new URL(page.url()).searchParams;
}

const libraries = (request: APIRequestContext, token: string) =>
  request.post('/api/mcp', {
    headers: {
      authorization: `Bearer ${token}`,
      accept: 'application/json, text/event-stream',
      'mcp-protocol-version': '2025-11-25',
    },
    data: {
      jsonrpc: '2.0',
      id: 1,
      method: 'tools/call',
      params: { name: 'list_libraries', arguments: {} },
    },
  });

test('an assistant is connected by signing in, then disconnected', async ({
  page,
  newPerson,
  newAccount,
  request,
  baseURL,
}) => {
  const person = await newPerson();
  const site = person.page;
  const account = await newAccount();
  const { page: address, verifier } = connection(baseURL!);
  await page.close();

  // Signing in comes first, then the request is still there.
  await site.goto(address);
  await expect(site.getByText(person.t('connect_sign_in'))).toBeVisible();
  await person.fillSignIn(account);
  await expect(person.heading(person.t('connect_title'))).toBeVisible();
  await expect(site.getByText(account.email)).toBeVisible();
  await expect(site.getByText('assistant.example', { exact: true })).toHaveCount(2);
  // What is asked is told, not chosen.
  const box = (name: string) => site.getByRole('checkbox', { name: person.t(name) });
  await expect(box('token_right_read_online')).toBeChecked();
  await expect(box('token_right_trash')).not.toBeChecked();
  await expect(site.getByText(person.t('connect_asked'))).toHaveCount(1);
  await expect(box('token_right_delete')).toHaveCount(0);

  const accepted = await answer(site, () => person.button('connect_accept').click());
  expect(accepted.get('state')).toBe('kept');
  expect(accepted.get('iss')).toBe(baseURL);
  const given = await request.post('/api/oauth/token', {
    form: {
      grant_type: 'authorization_code',
      client_id: assistant.id,
      code: accepted.get('code')!,
      redirect_uri: assistant.back,
      code_verifier: verifier,
      resource: `${baseURL}/api/mcp`,
    },
  });
  expect(given.status()).toBe(200);
  const { access_token: token, scope } = await given.json();
  expect(scope).toBe('catalogue read_online');

  await site.goto('/');
  const library = unique('Shared');
  await person.createLibrary(library);
  expect(await (await libraries(request, token)).text()).toContain(library);

  await person.menu('account', 'preferences');
  const dialog = person.dialog(person.t('preferences'));
  const known = dialog.getByRole('listitem').filter({ hasText: assistant.name });
  await expect(known).toContainText('assistant.example');
  const disconnect = `${person.t('assistant_disconnect')} ${assistant.name}`;
  await known.getByRole('button', { name: disconnect }).click();
  await known.getByRole('button', { name: person.t('assistant_disconnect_confirm') }).click();
  await expect(known).toHaveCount(0);
  expect((await libraries(request, token)).status()).toBe(401);
});

test('an assistant that is refused is told so, and gets nothing', async ({
  page,
  person,
  baseURL,
}) => {
  await page.goto(connection(baseURL!).page);
  const refused = await answer(page, () => person.button('connect_refuse').click());
  expect(refused.get('error')).toBe('access_denied');
  expect(refused.has('code')).toBe(false);

  // Someone else wants the answer: it goes nowhere.
  const stolen = connection(baseURL!).page.replace('%2Fback', '%2Fother');
  await page.goto(stolen);
  await expect(page.getByRole('alert')).toHaveText(person.t('rejected_assistant_address'));
  await expect(person.button('connect_accept')).toHaveCount(0);
});
