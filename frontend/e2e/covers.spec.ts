import { comic, epub, png } from './books';
import { expect, test, unique } from './fixtures';

// The cover of a document, chosen among the images that are available.
test('a cover is chosen, seen before it is saved, and kept', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Covers'));
  const info =
    '<ComicInfo><Pages><Page Image="0"/><Page Image="2" Type="FrontCover"/></Pages></ComicInfo>';
  await person.addBooks(comic('Nemo', 4, info));
  const edit = async () => {
    const record = await person.open('Nemo');
    await record.getByRole('button', { name: person.t('edit_metadata'), exact: true }).click();
    const form = person.dialog(person.t('edit_metadata'));
    return form.getByRole('group', { name: person.t('cover_choice'), exact: true });
  };
  let sent = 0;
  page.on('request', (request) => {
    if (request.method() === 'PUT' && request.url().endsWith('/cover')) sent += 1;
  });
  const option = (key: string) =>
    choice.getByRole('radio', { name: person.t(key).replace('{format}', 'CBZ') });

  const choice = await edit();
  await expect(option('cover_current')).toBeChecked();
  await option('cover_first_image').check();
  await expect(option('cover_named')).toBeVisible();
  // With the keyboard, from one to the other.
  await page.keyboard.press('ArrowUp');
  await expect(option('cover_named')).toBeChecked();

  // A dropped image does not become a book, nor a file of this one.
  const image = png(500, 700, [20, 90, 160]).toString('base64');
  const files = await page.evaluateHandle((content) => {
    const bytes = Uint8Array.from(atob(content), (letter) => letter.charCodeAt(0));
    const data = new DataTransfer();
    data.items.add(new File([bytes], 'mine.png', { type: 'image/png' }));
    return data;
  }, image);
  await choice.dispatchEvent('dragover', { dataTransfer: files });
  await choice.dispatchEvent('drop', { dataTransfer: files });
  await expect(option('new_cover')).toBeChecked();
  await expect(choice.getByText('500 × 700')).toBeVisible();

  // The server does not go to its own network for someone.
  await choice.getByLabel(person.t('cover_address')).fill('http://127.0.0.1/a.png');
  await page.keyboard.press('Enter');
  await expect(choice.getByRole('alert')).toHaveText(person.t('rejected_image_address'));
  await expect(option('new_cover')).toBeChecked();
  expect(sent).toBe(0);

  const form = person.dialog(person.t('edit_metadata'));
  await form.getByRole('button', { name: person.t('save'), exact: true }).click();
  await expect(form).toHaveCount(0);
  expect(sent).toBe(1);
  await expect(page.locator('.notice')).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(person.books).toHaveCount(1);
});

test('the images offered as cover do not overlap their names', async ({ person }) => {
  const { page } = person;
  await person.createLibrary(unique('Tiles'));
  const info =
    '<ComicInfo><Pages><Page Image="0"/><Page Image="2" Type="FrontCover"/></Pages></ComicInfo>';
  await person.addBooks(comic('Nemo', 4, info), epub('Bare', 'Ada Reader', 1));

  for (const [title, images] of [
    ['Nemo', 4],
    ['Bare', 2],
  ] as const) {
    const record = await person.open(title);
    await record.getByRole('button', { name: person.t('edit_metadata'), exact: true }).click();
    const form = person.dialog(person.t('edit_metadata'));
    const choice = form.getByRole('group', { name: person.t('cover_choice'), exact: true });
    // A wide image, then the smallest screen.
    await choice.getByLabel(person.t('replace_cover')).setInputFiles({
      name: 'wide.png',
      mimeType: 'image/png',
      buffer: png(900, 300, [20, 90, 160]),
    });
    const tiles = choice.locator('.choice');
    await expect(tiles).toHaveCount(images);
    await expect(choice.getByRole('radio', { name: person.t('new_cover') })).toBeChecked();
    const size = page.viewportSize()!;
    for (const width of [size.width, 360]) {
      await page.setViewportSize({ width, height: size.height });
      const faults = await tiles.evaluateAll((all) =>
        all.flatMap((tile, i) => {
          const box = (element: Element) => element.getBoundingClientRect();
          const outer = box(tile);
          const place = box(tile.querySelector('.image')!);
          const image = box(tile.querySelector('.image > *')!);
          const radio = box(tile.querySelector('input')!);
          const name = box(tile.querySelector('.caption span')!);
          const inside = (a: DOMRect, b: DOMRect) =>
            a.left >= b.left - 1 &&
            a.right <= b.right + 1 &&
            a.top >= b.top - 1 &&
            a.bottom <= b.bottom + 1;
          return [
            !inside(image, place) && 'the image leaves its place',
            ![place, radio, name].every((part) => inside(part, outer)) && 'a part leaves the tile',
            place.bottom > Math.min(radio.top, name.top) && 'the image is under its name',
            radio.right > name.left && 'the button is over the name',
            (radio.width > 24 || radio.width !== radio.height) && 'the button has another size',
            place.height !== box(all[0].querySelector('.image')!).height && 'places differ',
          ]
            .filter(Boolean)
            .map((fault) => `${i}: ${fault}`);
        }),
      );
      expect(faults, `${title}, ${width} pixels`).toEqual([]);
    }
    await page.setViewportSize(size);
    await page.keyboard.press('Escape');
    await page.getByRole('button', { name: person.t('unsaved_discard') }).click();
    await expect(form).toHaveCount(0);
    await page.keyboard.press('Escape');
  }
});
