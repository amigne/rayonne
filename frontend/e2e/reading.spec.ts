import type { Locator, Page } from '@playwright/test';
import { readFileSync } from 'node:fs';
import { comic, epub, illustrated, linked, pdf, type Sample } from './books';
import { expect, openRead, test, unique } from './fixtures';

const readers: { book: Sample; title: string; shown: (page: Page, n: number) => unknown }[] = [
  {
    title: 'Ulysses',
    book: epub('Ulysses', 'James Joyce'),
    shown: (page, n) =>
      expect(
        page.frameLocator('.reader__epub iframe').getByRole('heading', { name: `Chapter ${n}` }),
      ).toBeInViewport(),
  },
  {
    title: 'Atlas',
    book: pdf('Atlas'),
    shown: async (page, n) => {
      await expect(page.locator('.reader__bar')).toContainText(`${n} / 4`);
      await expect(page.locator('.pdfViewer').getByText(`Sheet ${n}`)).toBeInViewport();
    },
  },
  {
    title: 'Tintin',
    book: comic('Tintin'),
    shown: async (page, n) => {
      await expect(page.locator('.reader__bar')).toContainText(`${n} / 4`);
      const image = page.getByRole('img', { name: `Page ${n}`, exact: true });
      await expect(image).toBeInViewport();
      expect(await image.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(200);
    },
  },
];

for (const { title, book, shown } of readers) {
  test(`reading ${book.name}, and resuming later`, async ({ newPerson, newAccount }) => {
    const account = await newAccount();
    const reader = await newPerson();
    await reader.signIn(account);
    await reader.createLibrary(unique('Reading'));
    await reader.addBooks(book);

    const record = await reader.open(title);
    await record.getByRole('button', { name: reader.t('read'), exact: true }).click();
    await shown(reader.page, 1);
    await reader.button('next').click();
    await shown(reader.page, 2);
    await reader.button('next').click();
    await shown(reader.page, 3);
    await reader.button('prev').click();
    await shown(reader.page, 2);
    await reader.button('next').click();
    await shown(reader.page, 3);
    await reader.button('back').click();
    await expect(reader.dialog(title)).toBeVisible();

    // From another browser, so that only the server knows the place.
    const later = await newPerson();
    await later.signIn(account);
    const same = await later.open(title);
    await same.getByRole('button', { name: later.t('read'), exact: true }).click();
    await shown(later.page, 3);
  });
}

for (const [index, location] of [
  { cfi: 'epubcfi(/6/2!/4/2/1:0)' },
  { page: 1 },
  { page: 0 },
].entries()) {
  const { title, book, shown } = readers[index];
  test(`looking at a note of ${book.name} does not lose the place`, async ({ page, person }) => {
    await person.createLibrary(unique('Reading'));
    await person.addBooks(book);
    const format = book.name.split('.')[1].toUpperCase();
    const note = { id: '00000000-0000-0000-0000-000000000000', format, location };
    const rest = { excerpt: 'Kept words', note: null, color: 'yellow', shared: false };
    await page.route('**/annotations?*', (route) =>
      route.fulfill({ json: { annotations: [{ ...note, ...rest }], shared: [] } }),
    );
    const record = await person.open(title);
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
    await shown(page, 1);
    await person.button('next').click();
    await shown(page, 2);
    await person.button('next').click();
    await shown(page, 3);
    const list = page.locator('.reader').getByRole('button', { name: person.t('annotations') });
    await list.click();
    await page.getByRole('button', { name: /Kept words/ }).click();
    await shown(page, 1);
    await list.click();
    await person.button('resume_reading').click();
    await shown(page, 3);
    await list.click();
    await page.getByRole('button', { name: /Kept words/ }).click();
    await shown(page, 1);
    // Longer than it takes to save a place.
    await page.waitForTimeout(1500);
    await person.button('back').click();
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
    await shown(page, 3);
  });
}

test('the links of a PDF are followed, with a way back', async ({ page, person }) => {
  await person.createLibrary(unique('Reading'));
  await person.addBooks(pdf('Atlas', 4, true));
  const record = await person.open('Atlas');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  const { shown } = readers[1];
  await shown(page, 1);
  await page.locator('.annotationLayer a').first().click();
  await shown(page, 3);
  await person.button('resume_reading').click();
  await shown(page, 1);
  await expect(person.button('resume_reading')).toBeHidden();
});

test('choosing the format to read, found again later', async ({ newPerson, newAccount }) => {
  const [atlas, ulysses] = [readers[1], readers[0]];
  const account = await newAccount();
  const reader = await newPerson();
  await reader.signIn(account);
  await reader.createLibrary(unique('Reading'));
  await reader.addBooks(epub('Ulysses', 'James Joyce'), epub('Emma', 'Jane Austen'));
  let record = await reader.open('Ulysses');
  await expect(reader.button('read_choose')).toHaveCount(0);
  await record.locator('input[type=file]').setInputFiles(pdf('Ulysses'));

  const read = (format: string) =>
    record.getByRole('button', { name: `${reader.t('read')}, ${format}`, exact: true });
  await expect(read('EPUB')).toHaveText(`${reader.t('read')} · EPUB`);
  const triangle = reader.button('read_choose');
  const { width, height } = (await triangle.boundingBox())!;
  expect(Math.min(width, height)).toBeGreaterThanOrEqual(40);

  // With the keyboard only.
  await read('EPUB').focus();
  await reader.page.keyboard.press('Tab');
  await expect(triangle).toBeFocused();
  await reader.page.keyboard.press('Enter');
  await expect(record.getByRole('menuitemradio', { name: 'EPUB' })).toBeFocused();
  await expect(record.getByRole('menu')).toBeInViewport({ ratio: 1 });
  await reader.page.keyboard.press('Escape');
  await expect(record).toBeVisible();
  await reader.page.keyboard.press('Enter');
  await reader.page.keyboard.press('ArrowDown');
  await reader.page.keyboard.press('Enter');
  await expect(read('PDF')).toBeVisible();
  await read('PDF').click();
  await atlas.shown(reader.page, 1);
  await reader.button('next').click();
  await atlas.shown(reader.page, 2);
  await reader.button('back').click();
  await expect(read('PDF')).toBeVisible();

  // The other format has its own place.
  await triangle.click();
  await record.getByRole('menuitemradio', { name: 'EPUB' }).click();
  await read('EPUB').click();
  await ulysses.shown(reader.page, 1);
  await reader.button('back').click();
  await expect(read('EPUB')).toBeVisible();
  await triangle.click();
  await record.getByRole('menuitemradio', { name: 'PDF' }).click();
  await read('PDF').click();
  await atlas.shown(reader.page, 2);
  await reader.button('next').click();
  await atlas.shown(reader.page, 3);
  await reader.button('back').click();
  await expect(read('PDF')).toBeVisible();

  const later = await newPerson();
  await later.signIn(account);
  record = await later.open('Ulysses');
  await expect(read('PDF')).toBeVisible();
});

for (const [what, chapters] of [
  ['with fewer chapters', 1],
  ['whose last chapter is shorter', 4],
] as const) {
  test(`reading an EPUB that was replaced by one ${what}`, async ({ page, person }) => {
    const title = 'Middlemarch';
    await person.createLibrary(unique('Reading'));
    await person.addBooks(epub(title, 'George Eliot', 4, 'The end'));
    const record = await openRead(person, title, 'The end');
    await record.getByRole('button', { name: 'The end', exact: true }).click();
    const inside = page.frameLocator('.reader__epub iframe');
    await expect(inside.getByRole('heading', { name: 'The end' })).toBeInViewport();
    const saved = page.waitForResponse(
      (r) => r.request().method() === 'PUT' && !!r.request().postData()?.includes('/8!'),
    );
    await person.button('prev').click();
    await saved;
    await person.button('back').click();

    await record.locator('input[type=file]').setInputFiles(epub(title, 'George Eliot', chapters));
    const question = person.dialog(person.t('format_replace').replace('{format}', 'EPUB'));
    await question.getByRole('button', { name: person.t('format_replace_yes') }).click();
    const done = person.t('format_replaced').replace('{format}', 'EPUB').replace('{title}', title);
    await expect(page.getByText(done)).toBeVisible();
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
    const heading = inside.getByRole('heading', { name: /Chapter [14]/ });
    await expect(heading).toBeInViewport({ timeout: 20_000 });
    if (chapters > 1) return;
    // It can be asked for again: the file could have been slow.
    await person.button('resume_reading').click();
    await expect(page.getByText(person.t('place_lost'))).toBeVisible({ timeout: 20_000 });
    await expect(heading).toBeInViewport({ timeout: 20_000 });
    await expect(person.button('resume_reading')).toBeVisible();
  });
}

test('an EPUB without its table of contents opens, and a lost highlight does not block it', async ({
  page,
  person,
}) => {
  await person.createLibrary(unique('Reading'));
  await person.addBooks(epub('Felix Holt', 'George Eliot', 4, '', [], false));
  const lost = {
    id: '00000000-0000-0000-0000-000000000000',
    format: 'EPUB',
    location: { cfi: 'epubcfi(/6/40!/4/2/1:0)' },
    excerpt: 'Lost words',
    note: null,
    color: 'yellow',
    shared: false,
  };
  await page.route('**/annotations?*', (route) =>
    route.fulfill({ json: { annotations: [lost], shared: [] } }),
  );
  const record = await person.open('Felix Holt');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  await readers[0].shown(page, 1);
  const saved = page.waitForRequest((r) => r.method() === 'PUT' && r.url().endsWith('/position'));
  await person.button('next').click();
  await readers[0].shown(page, 2);
  await saved;
  await page
    .locator('.reader')
    .getByRole('button', { name: person.t('annotations') })
    .click();
  await page.getByRole('button', { name: /Lost words/ }).click();
  await expect(page.getByText(person.t('place_lost'))).toBeVisible({ timeout: 20_000 });
  await readers[0].shown(page, 2);
  await person.button('next').click();
  await readers[0].shown(page, 3);
});

test('a passage of an EPUB is highlighted once it is entirely selected', async ({
  page,
  person,
}) => {
  await person.createLibrary(unique('Reading'));
  await person.addBooks(epub('Silas Marner', 'George Eliot'));
  const record = await person.open('Silas Marner');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  await readers[0].shown(page, 1);
  const heading = page.frameLocator('.reader__epub iframe').getByRole('heading').first();
  const select = (length: number): Promise<void> =>
    heading.evaluate((element, end) => {
      const text = element.ownerDocument.createTreeWalker(element, 4).nextNode()!;
      element.ownerDocument.getSelection()!.setBaseAndExtent(text, 0, text, end);
    }, length);
  const words = (await heading.innerText()).trim();
  await expect(person.button('highlight')).toBeDisabled();
  await select(2);
  await expect(person.button('highlight')).toBeEnabled();
  // People stop for a moment before they go on.
  await page.waitForTimeout(600);
  await select(words.length);
  await page.waitForTimeout(600);
  const list = (count: number): Locator =>
    page.getByRole('button', { name: `${person.t('annotations')} (${count})` });
  await expect(list(0)).toBeVisible();
  await person.button('highlight').click();
  await list(1).click();
  await expect(page.getByRole('button', { name: `“${words}”` })).toBeVisible();
  await expect(person.button('highlight')).toBeDisabled();
});

test('a large EPUB opens from a part of its file, and goes on after a cut', async ({
  page,
  person,
}) => {
  const book = illustrated('Romola', 12);
  await person.createLibrary(unique('Reading'));
  await person.addBooks(book);
  let received = 0;
  page.on('response', (answer) => {
    if (!answer.url().endsWith('/formats/EPUB/read')) return;
    received += Number(answer.headers()['content-length']);
  });
  const record = await person.open('Romola');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  const plate = (n: number): Promise<void> =>
    expect
      .poll(() =>
        page
          .frameLocator('.reader__epub iframe')
          .getByRole('img', { name: `Plate ${n}`, exact: true })
          .evaluate((image: HTMLImageElement) => image.naturalWidth)
          .catch(() => 0),
      )
      .toBe(200);
  await plate(1);
  // The next chapter is prepared, and no other.
  await expect.poll(() => received).toBeGreaterThan(2 << 20);
  expect(received).toBeLessThan(book.buffer.length / 3);

  const path = '**/formats/EPUB/read';
  await page.route(path, (route) => route.fulfill({ status: 404 }));
  await person.button('next').click();
  await plate(2);
  await person.button('next').click();
  const told = page.getByRole('alert');
  await expect(told).toBeVisible();
  await plate(2);
  await page.unroute(path);
  await told.getByRole('button').click();
  await plate(3);
  await expect(told).toBeHidden();
});

/** A file of the tests of the server, made with another program. */
for (const name of ['newer.azw3', 'older.mobi']) {
  test(`a book for Kindle is read once it is ready, with its links and its images: ${name}`, async ({
    page,
    person,
  }) => {
    await person.createLibrary(unique('Kindle'));
    await person.addBooks({
      name: name,
      mimeType: 'application/octet-stream',
      buffer: readFileSync(`../backend/testdata/kindle/${name}`),
    });
    const record = await person.open('Écueils & albatros');
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
    const inside = page.frameLocator('.reader__epub iframe');
    const first = inside.getByText('Un écueil fuyant', { exact: true });
    // The server makes what it sends in the background.
    await expect(first).toBeInViewport({ timeout: 45_000 });
    const map = inside.locator('img');
    await expect
      .poll(() => map.evaluate((image: HTMLImageElement) => image.naturalWidth))
      .toBe(200);
    await inside.getByRole('link', { name: 'l’albatros' }).click();
    await expect(inside.getByText('Souvent, pour s’amuser')).toBeInViewport();
    await person.button('resume_reading').click();
    await expect(first).toBeInViewport();
  });
}

for (const isRtl of [false, true]) {
  const way = isRtl ? 'from right to left' : 'from left to right';
  test(`the arrows turn the pages of an EPUB ${way}, also from its text`, async ({
    page,
    person,
  }) => {
    await person.createLibrary(unique('Reading'));
    await person.addBooks(epub('Arabesque', 'A. Author', 4, '', [], true, isRtl));
    const record = await person.open('Arabesque');
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
    await readers[0].shown(page, 1);
    const [forward, back] = isRtl ? ['ArrowLeft', 'ArrowRight'] : ['ArrowRight', 'ArrowLeft'];
    await page.keyboard.press(forward);
    await readers[0].shown(page, 2);
    // The text has its own window, which takes the keys once it is touched.
    await page.frameLocator('.reader__epub iframe').getByText('Text of the chapter.').click();
    await page.keyboard.press(forward);
    await readers[0].shown(page, 3);
    await page.keyboard.press(back);
    await readers[0].shown(page, 2);
    await expect(page.getByTitle(person.t('document_text'))).toBeVisible();
  });
}

test('the links of an EPUB are followed, with a way back', async ({ page, person }) => {
  await person.createLibrary(unique('Reading'));
  await person.addBooks(linked('Adam Bede'));
  const record = await person.open('Adam Bede');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  await readers[0].shown(page, 1);
  const inside = page.frameLocator('.reader__epub iframe');
  // The image before it is missing.
  const map = inside.getByRole('img', { name: 'Map' });
  await expect
    .poll(() => map.evaluate((image: HTMLImageElement) => image.naturalWidth))
    .toBeGreaterThan(0);

  await inside.getByRole('link', { name: 'The note' }).click();
  await expect(inside.getByText('The text of the note.')).toBeInViewport();
  await person.button('resume_reading').click();
  await readers[0].shown(page, 1);
  await expect(person.button('resume_reading')).toBeHidden();

  await inside.getByRole('link', { name: 'The note' }).click();
  await expect(inside.getByText('The text of the note.')).toBeInViewport();
  await person.button('next').click();
  await readers[0].shown(page, 2);
  await person.button('resume_reading').click();
  await readers[0].shown(page, 1);

  await map.click();
  await readers[0].shown(page, 2);
  await person.button('resume_reading').click();
  await readers[0].shown(page, 1);

  await page.context().route('https://example.org/', (route) => route.fulfill({ body: 'A site' }));
  const site = page.waitForEvent('popup');
  await inside.getByRole('link', { name: 'The site' }).click();
  await expect((await site).getByText('A site')).toBeVisible();
  await readers[0].shown(page, 1);
});

for (const [name, book] of [
  ['a PDF', pdf('Leaflet', 1)],
  ['a comic', comic('Leaflet', 1)],
  ['an EPUB', epub('Leaflet', 'A. Author', 1)],
] as const) {
  test(`${name} of one page is read once it is shown`, async ({ page, person }) => {
    await person.createLibrary(unique('Reading'));
    await person.addBooks(book);
    const record = await person.open('Leaflet');
    const saved = page.waitForResponse(
      (r) => r.request().method() === 'PUT' && r.url().endsWith('/position'),
    );
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
    if (name === 'a PDF') {
      // Its page can be higher than the screen.
      await expect(page.locator('.pdfViewer').getByText('Sheet 1')).toBeVisible();
      await page.locator('.scroll').focus();
      await page.keyboard.press('End');
    }
    await saved;
    await person.button('back').click();
    await expect(record.getByLabel(person.t('reading_status'))).toHaveValue('read');
  });
}

test('a place that cannot be read is not lost', async ({ page, person }) => {
  await person.createLibrary(unique('Reading'));
  await person.addBooks(epub('Romola', 'George Eliot'));
  await page.route('**/position?*', (route) => route.fulfill({ status: 503 }));
  const sent: string[] = [];
  page.on('request', (r) => r.method() === 'PUT' && sent.push(r.url()));
  const record = await person.open('Romola');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  await expect(page.locator('.reader .error')).toBeVisible();
  await person.button('back').click();
  expect(sent.filter((url) => url.endsWith('/position'))).toEqual([]);
  await page.unroute('**/position?*');
  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  await readers[0].shown(page, 1);
});

test('a file keeps its name, whatever its letters', async ({ page, person }) => {
  await person.createLibrary(unique('Names'));
  await person.addBooks({ ...epub('Summer', 'A. Author'), name: 'Été «日本».epub' });
  const record = await person.open('Summer');

  const started = page.waitForEvent('download');
  await record.getByRole('button', { name: `${person.t('download')} EPUB` }).click();
  const file = await started;
  expect(file.suggestedFilename()).toBe('Été «日本».epub');
  // The server may have made it smaller already: only its kind is sure.
  const start = readFileSync(await file.path())
    .subarray(0, 4)
    .toString('latin1');
  expect(start).toBe('PK\x03\x04');

  await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  const chapter = page.frameLocator('.reader__epub iframe').getByRole('heading');
  await expect(chapter.first()).toBeInViewport();
});

test('a PDF reader that does not load says why, and comes back to the document', async ({
  page,
  person,
}) => {
  await person.createLibrary(unique('Updates'));
  await person.addBooks(pdf('Atlas'));
  const logged: string[] = [];
  page.on('console', (message) => {
    if (message.type() === 'error') logged.push(message.text());
  });
  const read = async () => {
    const record = await person.open('Atlas');
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  };
  const sheet = page.locator('.pdfViewer').getByText('Sheet 1');

  // Blocked, by an extension for example.
  const script = '**/assets/PdfPages-*.js*';
  await page.route(script, (route) => route.abort());
  await read();
  const alert = page.getByRole('alert');
  await expect(alert).toContainText(person.t('pdf_reader_missing'));
  expect(logged.join()).toContain('A part of the interface could not be loaded');
  await page.unroute(script);
  await alert.getByRole('button', { name: person.t('part_retry') }).click();
  await expect(sheet).toBeInViewport();
  await expect(page.locator('.reader__bar')).toContainText('1 / 4');

  // Gone, since the server was updated: only what the page asks by itself tells it.
  await page.reload();
  await page.route(script, (route) => route.fulfill({ status: 404 }));
  await page.route(
    (url) => url.pathname === '/',
    (route) =>
      route.request().isNavigationRequest()
        ? route.fallback()
        : route.fulfill({
            contentType: 'text/html',
            body: '<script type="module" src="/assets/index-next.js"></script><div id="app"></div>',
          }),
  );
  await read();
  await expect(alert).toContainText(person.t('part_outdated'));
  await page.unroute(script);
  await alert.getByRole('button', { name: person.t('part_reload') }).click();
  await expect(sheet).toBeInViewport();

  // The program that reads the file, which is loaded after the rest.
  const worker = '**/assets/pdf.worker*';
  await page.reload();
  await page.route(worker, (route) => route.abort());
  await read();
  await expect(alert).toContainText(person.t('part_outdated'));
  await page.unroute(worker);

  // One failure of the first request is not told.
  await page.reload();
  let failed = false;
  await page.route('**/formats/PDF/read', (route) => {
    if (failed) return route.fallback();
    failed = true;
    return route.abort();
  });
  await read();
  await expect(sheet).toBeInViewport();
  expect(failed).toBe(true);
});

for (const [name, book, path] of [
  ['an EPUB', epub('Ulysses', 'James Joyce'), '**/formats/EPUB/read'],
  ['a comic', comic('Ulysses'), '**/formats/CBZ/pages/0'],
] as const) {
  test(`the reader is not white while ${name} is loading`, async ({ page, person }) => {
    await person.createLibrary(unique('Slow'));
    await person.addBooks(book);
    let answers = () => {};
    const slow = new Promise<void>((done) => (answers = done));
    let cut = true;
    await page.route(path, async (route) => {
      if (cut) return route.abort('connectionreset');
      await slow;
      return route.fallback();
    });
    const record = await person.open('Ulysses');
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();

    // Cut: it can be asked for again.
    const alert = page.getByRole('alert');
    await expect(alert).toContainText(person.t('error_network'));
    cut = false;
    await alert.getByRole('button', { name: person.t('part_retry') }).click();
    await expect(alert).toBeHidden();
    await expect(page.locator('.waiting')).toContainText(person.t('loading'));
    await expect(page.getByRole('status').getByText(person.t('loading'))).toBeAttached();
    if (name === 'an EPUB') {
      await expect(person.button('next')).toBeDisabled();
      await expect(person.button('double_page')).toBeDisabled();
    }
    answers();
    await readers[name === 'an EPUB' ? 0 : 2].shown(page, 1);
    await expect(page.locator('.waiting')).toBeHidden();
    await expect(page.getByRole('status').getByText(person.t('opened'))).toBeAttached();
    await expect(person.button('next')).toBeEnabled();
  });
}

test('a manga opens from right to left, whatever its format', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Manga'));
  const info = '<ComicInfo><Title>Akira</Title><Manga>YesAndRightToLeft</Manga></ComicInfo>';
  await person.addBooks(comic('Akira', 4, info), pdf('Uzumaki'), epub('Nana', 'Ai Yazawa'));
  for (const title of ['Uzumaki', 'Nana']) {
    const record = await person.open(title);
    await record.getByRole('button', { name: person.t('edit_metadata') }).click();
    const form = person.dialog(person.t('edit_metadata'));
    await form.locator('select').first().selectOption('manga');
    await form.getByRole('button', { name: person.t('save'), exact: true }).click();
    await expect(form).toBeHidden();
    await record.getByRole('button', { name: person.t('close') }).click();
  }
  const read = async (title: string) => {
    const record = await person.open(title);
    await record.getByRole('button', { name: person.t('read'), exact: true }).click();
  };
  const chapter = (n: number) =>
    page.frameLocator('.reader__epub iframe').getByRole('heading', { name: `Chapter ${n}` });
  const bar = page.locator('.reader__bar');
  const shown = {
    Akira: (n: number) => expect(bar).toContainText(`${n} / 4`),
    Uzumaki: (n: number) => expect(bar).toContainText(`${n} / 4`),
    Nana: (n: number) => expect(chapter(n)).toBeInViewport(),
  };
  for (const [title, at] of Object.entries(shown)) {
    await read(title);
    await at(1);
    await person.button('reading_rtl').focus();
    await page.keyboard.press('ArrowLeft');
    await at(2);
    await page.keyboard.press('ArrowRight');
    await at(1);
    await person.button('reading_rtl').click();
    await expect(person.button('reading_ltr')).toBeVisible();
    await at(1);
    await page.keyboard.press('ArrowRight');
    await at(2);
    await person.button('back').click();
    await person
      .dialog(title)
      .getByRole('button', { name: person.t('close') })
      .click();
  }
  // Of two pages side by side, the first one is on the right.
  await read('Uzumaki');
  await person.button('reading_ltr').click();
  await person.button('double_page').click();
  const left = async (n: number) =>
    (await page.locator(`.pdfViewer .page[data-page-number="${n}"]`).boundingBox())!.x;
  await expect.poll(async () => (await left(2)) > (await left(3))).toBe(true);
});
