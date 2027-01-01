import type { Book } from 'epubjs';
import type { default as Section } from 'epubjs/types/section';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { zip } from '../e2e/books';
import { openBook, type EpubFiles } from '../src/lib/epub-files';
import type { PartialFile } from '../src/lib/remote';

const page = (body: string, head = ''): string =>
  `<html xmlns="http://www.w3.org/1999/xhtml" xmlns:xlink="http://www.w3.org/1999/xlink"><head><title>t</title>${head}</head><body>${body}</body></html>`;

/** A book of these pages, large enough to be read in pieces. */
function archive(pages: string[], others: [string, string][]): Buffer {
  const items = pages.map(
    (_, n) => `<item id="c${n}" href="c${n}.xhtml" media-type="application/xhtml+xml"/>`,
  );
  const more = others.map(([name], n) => `<item id="o${n}" href="${name}" media-type="font/ttf"/>`);
  return zip([
    ['padding', Buffer.alloc(3 << 20)],
    [
      'META-INF/container.xml',
      '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="in/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>',
    ],
    [
      'in/book.opf',
      `<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata/><manifest>${items.join('')}${more.join('')}</manifest><spine>${pages.map((_, n) => `<itemref idref="c${n}"/>`).join('')}</spine></package>`,
    ],
    ...pages.map((text, n): [string, string] => [`in/c${n}.xhtml`, text]),
    ...others.map(([name, text]): [string, string] => [`in/${name}`, text]),
  ]);
}

let blobs: Map<string, Blob>;
let asked: number;
let isCut: boolean;

async function open(pages: string[], others: [string, string][] = []) {
  const bytes = archive(pages, others);
  const file: PartialFile = {
    size: bytes.length,
    async read(begin, end) {
      if (isCut) throw new TypeError('cut');
      asked += end - begin;
      return Uint8Array.from(bytes.subarray(begin, end)).buffer;
    },
  };
  const whole = vi.fn();
  const opened = await openBook(file, whole);
  await opened.book.opened;
  expect(whole).not.toHaveBeenCalled();
  return opened;
}

const show = async (book: Book, n: number): Promise<Document> => {
  const section = book.spine.get(n) as Section;
  const html = (await section.render(book.load.bind(book) as never)) as unknown as string;
  return new DOMParser().parseFromString(html, 'application/xhtml+xml');
};
const textAt = (url: string | null | undefined): Promise<string> =>
  new Response(blobs.get(url!.split('#')[0])).text();
/** Between two parts of its work, nothing loads for a moment. */
async function settle(files: EpubFiles): Promise<void> {
  for (let quiet = 0; quiet < 5; quiet++) {
    await new Promise((r) => setTimeout(r, 10));
    if (files.isLoading) quiet = -1;
  }
}

beforeEach(() => {
  blobs = new Map();
  [asked, isCut] = [0, false];
  let last = 0;
  // Those of Node, that `Response` can read.
  vi.stubGlobal(
    'Blob',
    class {
      constructor(parts: BlobPart[], options: BlobPropertyBag) {
        const blob = new (process.getBuiltinModule('buffer').Blob)(
          parts as never,
          options as never,
        );
        return blob;
      }
    },
  );
  URL.createObjectURL = (blob) => {
    blobs.set(`blob:${++last}`, blob as Blob);
    return `blob:${last}`;
  };
  URL.revokeObjectURL = (url) => blobs.delete(url);
});
afterEach(() => vi.unstubAllGlobals());

it('only takes what a page needs out of the archive', async () => {
  const { book } = await open(
    [page('<img src="a%20b.png"/><img src="none.png"/><a href="c1.xhtml">next</a>'), page('')],
    [
      ['a b.png', 'an image'],
      ['other.png', 'x'.repeat(200_000)],
    ],
  );
  const shown = await show(book, 0);
  const [image, missing] = shown.querySelectorAll('img');
  expect(await textAt(image.getAttribute('src'))).toBe('an image');
  expect(blobs.get(image.getAttribute('src')!)!.type).toBe('image/png');
  // One that the book does not have does not shift the next ones.
  expect(missing.getAttribute('src')).toBe('none.png');
  expect(shown.querySelector('a')!.getAttribute('href')).toBe('c1.xhtml');
  expect(asked).toBeLessThan(150_000);
});

it('finds what styles ask for, one from the other', async () => {
  const css = `@import "two.css"; @import url(two.css) screen;
    @font-face { src: url('f/font.ttf') format("x"), url(data:font/ttf;base64,AA) }`;
  const { book } = await open(
    [
      page(
        '<p style="background: url(a.svg#top)">x</p><svg><image xlink:href="a.svg"/><use href="#in"/></svg>',
        '<link rel="stylesheet" href="css/one.css"/><style>p { background: url("a.svg") }</style>',
      ),
    ],
    [
      ['css/one.css', css],
      ['css/two.css', '@import "one.css"; p { background: url(../a.svg) }'],
      ['css/f/font.ttf', 'a font'],
      ['a.svg', '<svg/>'],
    ],
  );
  const shown = await show(book, 0);
  const sheet = await textAt(shown.querySelector('link')!.getAttribute('href'));
  expect(sheet).toContain('url(data:font/ttf;base64,AA)');
  expect(sheet).toContain('") screen;');
  const urls = [...sheet.matchAll(/url\("(blob:\d+)"\)/g)].map(([, url]) => url);
  expect(urls).toHaveLength(3);
  expect(await textAt(urls[2])).toBe('a font');
  expect(blobs.get(urls[2])!.type).toBe('font/ttf');
  expect(await textAt(urls[0])).toMatch(/background: url\("blob:\d+"\)/);
  const image = shown.querySelector('image')!.getAttribute('xlink:href')!;
  expect(await textAt(image)).toBe('<svg/>');
  expect(shown.querySelector('p')!.getAttribute('style')).toBe(`background: url("${image}#top")`);
  expect(shown.querySelector('style')!.textContent).toBe(`p { background: url("${image}") }`);
  expect(shown.querySelector('use')!.getAttribute('href')).toBe('#in');
});

it('prepares the next page, and frees those that are far', async () => {
  const names = ['a', 'b', 'c', 'd', 'e'];
  const { book, files } = await open(
    names.map((name) => page(`<img src="${name}.png"/><img src="all.png"/>`)),
    [...names, 'all'].map((name) => [`${name}.png`, name]),
  );
  const kept = async (): Promise<string[]> =>
    (await Promise.all([...blobs.keys()].map(textAt))).sort();
  await show(book, 0);
  files.around(0);
  await settle(files);
  await vi.waitFor(async () => expect(await kept()).toEqual(['a', 'all', 'b']));
  isCut = true;
  await show(book, 1);
  isCut = false;
  for (const n of [1, 2, 3]) {
    await show(book, n);
    files.around(n);
    await settle(files);
  }
  await vi.waitFor(async () => expect(await kept()).toEqual(['all', 'c', 'd', 'e']));
  files.close();
  await settle(files);
  expect(blobs.size).toBe(0);
});

it('tells what did not come, and asks for it again', async () => {
  const { book, files } = await open(
    [page('<img src="a.png" alt="A"/>', '<link rel="stylesheet" href="s.css"/>'), page('')],
    [
      ['a.png', 'an image'],
      ['s.css', 'p {}'],
    ],
  );
  isCut = true;
  await expect(show(book, 1)).rejects.toBeInstanceOf(TypeError);
  expect(files.takeError()).toBeInstanceOf(TypeError);
  expect(files.takeError()).toBeUndefined();
  isCut = false;
  const section = book.spine.get(0) as Section;
  await section.load(book.load.bind(book) as never);
  isCut = true;
  const shown = await show(book, 0);
  expect(shown.querySelector('img')!.hasAttribute('src')).toBe(false);
  expect(files.missing.get(0)).toBeInstanceOf(TypeError);
  isCut = false;
  expect(await textAt((await show(book, 0)).querySelector('img')!.getAttribute('src'))).toBe(
    'an image',
  );
  expect(files.missing.size).toBe(0);
});
