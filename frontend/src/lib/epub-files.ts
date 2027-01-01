// Gives epub.js the files of a book when it needs them. By itself, it wants the whole archive
// in memory, and takes all its images and fonts out before it shows a page.

import ePub, { type Book } from 'epubjs';
import type { default as Section } from 'epubjs/types/section';
import { inMemory, type PartialFile } from './remote';
import { NotReadable, openZip, type Archive } from './unzip';

/** Below this size, one request for the whole file is faster than several for its parts. */
const SMALL = 2 << 20;
/** Style sheets that a page asks for, one from the other: they can ask for each other. */
const MAX_IMPORTS = 32;
const HOST = 'http://book.invalid';

const TYPES: Record<string, string> = {
  css: 'text/css',
  gif: 'image/gif',
  jpeg: 'image/jpeg',
  jpg: 'image/jpeg',
  png: 'image/png',
  svg: 'image/svg+xml',
  webp: 'image/webp',
};
const PAGES: Record<string, DOMParserSupportedType> = {
  htm: 'text/html',
  html: 'text/html',
  ncx: 'text/xml',
  opf: 'text/xml',
  xhtml: 'application/xhtml+xml',
  xml: 'text/xml',
};

/** What the types of epub.js leave out, or make private. */
interface Inside {
  archived: boolean;
  archive: unknown;
  spine: {
    hooks: { serialize: { register(task: (html: string, of: Section) => Promise<void>): void } };
    get(index: number): Section | null;
  };
  packaging?: { manifest: Record<string, { href: string; type: string }> };
  unarchive(content: ArrayBuffer): Promise<unknown>;
  replacements(): Promise<void>;
  open(content: ArrayBuffer, type: string): Promise<unknown>;
  emit(type: string, ...of: unknown[]): void;
}

/** A file that pages use, as an address that they can show. */
interface Made {
  url: string;
  /** It, and the style sheets made for it. */
  urls: string[];
  /** Files that it needs itself. */
  needs: string[];
}

const extension = (name: string): string => /\.(\w+)$/.exec(name)?.[1].toLowerCase() ?? '';

/** The name in the archive of a file that another one asks for, and what follows it. */
function nameOf(href: string, from: string): { name: string; hash: string } | null {
  try {
    const url = new URL(href, HOST + from);
    if (url.origin !== HOST) return null;
    return { name: decodeURIComponent(url.pathname).slice(1), hash: url.hash };
  } catch {
    return null;
  }
}

/** The address of a file of the archive, as epub.js writes them. */
const pathOf = (name: string): string => '/' + name.split('/').map(encodeURIComponent).join('/');

/**
 * Opens a book from the parts of its file. `getWhole` gives all of it, for an archive that
 * can only be read that way.
 */
export async function openBook(
  file: PartialFile,
  getWhole: () => Promise<Blob>,
): Promise<{ book: Book; files: EpubFiles }> {
  const book = ePub();
  const inside = book as unknown as Inside;
  let archive: Archive;
  try {
    const isSmall = file.size <= SMALL;
    archive = await openZip(isSmall ? inMemory(new Blob([await file.read(0, file.size)])) : file);
  } catch (e) {
    if (!(e instanceof NotReadable)) throw e;
    await inside.unarchive(await (await getWhole()).arrayBuffer());
    const { zip } = inside.archive as { zip: JsZip };
    archive = {
      has: (name) => zip.file(name) !== null,
      read: (name) => zip.file(name)!.async('uint8array'),
    };
  }
  return { book, files: new EpubFiles(book, archive) };
}

interface JsZip {
  file(name: string): { async(type: 'uint8array'): Promise<Uint8Array<ArrayBuffer>> } | null;
}

export class EpubFiles {
  /** Why the images or the styles of a section are not all there. */
  missing = new Map<number, unknown>();

  #book: Inside;
  #archive: Archive;
  #documents = new Map<string, Promise<Document>>();
  #made = new Map<string, Promise<Made>>();
  /** The files that each section uses. */
  #used = new Map<number, Set<string>>();
  #busy = new Set<number>();
  #lastShown = -1;
  #loading = 0;
  #error: unknown;
  #isClosed = false;

  constructor(book: Book, archive: Archive) {
    this.#book = book as unknown as Inside;
    this.#archive = archive;
    const inside = this.#book;
    inside.unarchive = async () => {
      inside.archive = { request: (path: string) => this.#request(path), destroy() {} };
    };
    // It would prepare the files of all the sections.
    inside.replacements = async () => {};
    inside.spine.hooks.serialize.register(async (_, section) => {
      section.output = await this.#show(section);
    });
    inside.open(new ArrayBuffer(0), 'binary').catch((e) => inside.emit('openFailed', e));
  }

  /** Something that someone waits for is on its way. */
  get isLoading(): boolean {
    return this.#loading > 0;
  }

  /** Why a section did not come, since this was last asked. */
  takeError(): unknown {
    const error = this.#error;
    this.#error = undefined;
    return error;
  }

  /** Prepares the section after this one, and frees those that are far from it. */
  around(index: number): void {
    const section = this.#book.spine.get(index);
    if (!section || this.#isClosed) return;
    const next = section.next();
    const previous = section.prev();
    const near = new Set([index, next?.index, previous?.index, this.#lastShown, ...this.#busy]);
    for (const other of [...this.#used.keys()]) {
      if (near.has(other)) continue;
      const far = this.#book.spine.get(other);
      this.#used.delete(other);
      this.missing.delete(other);
      if (far?.url) this.#documents.delete(far.url);
      far?.unload();
    }
    void this.#free();
    if (next?.url && !this.#used.has(next.index)) {
      const uses = new Set<string>();
      this.#used.set(next.index, uses);
      this.#document(next.url)
        .then((page) => this.#complete(page, next.url!, uses))
        // It is asked for again when it is shown.
        .catch(() => this.#used.delete(next.index));
    }
  }

  close(): void {
    this.#isClosed = true;
    this.#used.clear();
    this.#busy.clear();
    void this.#free();
  }

  /** Gives back the memory of the files that no section uses. */
  async #free(): Promise<void> {
    const made = new Map<string, Made | null>();
    // A style sheet only tells what it needs once it is made.
    while ([...this.#made.keys()].some((name) => !made.has(name))) {
      for (const [name, making] of [...this.#made]) made.set(name, await making.catch(() => null));
    }
    const kept = new Set([...this.#used.values()].flatMap((names) => [...names]));
    for (const name of [...kept]) made.get(name)?.needs.forEach((need) => kept.add(need));
    for (const [name, one] of made) {
      if (!one || kept.has(name) || !this.#made.delete(name)) continue;
      one.urls.forEach((url) => URL.revokeObjectURL(url));
    }
  }

  /** What epub.js asks for: the pages of the book, and those that describe it. */
  async #request(path: string): Promise<Document> {
    this.#loading++;
    try {
      return await this.#document(path);
    } catch (e) {
      const at = nameOf(path, '/');
      if (at && this.#archive.has(at.name)) this.#error = e;
      throw e;
    } finally {
      this.#loading--;
    }
  }

  #document(path: string): Promise<Document> {
    let page = this.#documents.get(path);
    if (!page) {
      page = this.#parse(path);
      this.#documents.set(path, page);
      page.catch(() => this.#documents.delete(path));
    }
    return page;
  }

  async #parse(path: string): Promise<Document> {
    const at = nameOf(path, '/');
    const name = at && this.#archive.has(at.name) ? at.name : decodeURIComponent(path.slice(1));
    const text = new TextDecoder().decode(await this.#archive.read(name));
    return new DOMParser().parseFromString(text, PAGES[extension(name)] ?? 'application/xhtml+xml');
  }

  /** The page of a section, with addresses that the browser can open. */
  async #show(section: Section): Promise<string> {
    const { index, url, document } = section;
    const uses = new Set<string>();
    this.#loading++;
    this.#busy.add(index);
    this.#used.set(index, uses);
    try {
      const { page, error } = await this.#complete(document as Document, url ?? '/', uses);
      if (error === undefined) this.missing.delete(index);
      else this.missing.set(index, error);
      return new XMLSerializer().serializeToString(page);
    } finally {
      this.#lastShown = index;
      this.#busy.delete(index);
      this.#loading--;
    }
  }

  /** A copy of a page: its places are found in the original. */
  async #complete(
    original: Document,
    path: string,
    uses: Set<string>,
  ): Promise<{ page: Document; error?: unknown }> {
    const page = original.cloneNode(true) as Document;
    const work: Promise<unknown>[] = [];
    let error: unknown;
    const address = (href: string): Promise<string | null> =>
      this.#address(href, path, uses).catch((e) => {
        error ??= e;
        return '';
      });

    for (const element of page.querySelectorAll('*')) {
      if (['a', 'area', 'base', 'iframe', 'script'].includes(element.localName)) continue;
      for (const attribute of [...element.attributes]) {
        const { localName: name, value } = attribute;
        if (['src', 'href', 'poster', 'data'].includes(name)) {
          work.push(
            address(value).then((url) => {
              if (url) attribute.value = url;
              // It would be asked from the server, which does not have it.
              else if (url === '') element.removeAttributeNode(attribute);
            }),
          );
        } else if (name === 'srcset') {
          const choices = value.split(/,\s+/).map(async (choice) => {
            const [href, ...size] = choice.trim().split(/\s+/);
            return [(await address(href)) ?? href, ...size].join(' ');
          });
          work.push(Promise.all(choices).then((all) => (attribute.value = all.join(', '))));
        } else if (name === 'style' && value.includes('url(')) {
          work.push(this.#style(value, address).then((css) => (attribute.value = css)));
        }
      }
      if (element.localName === 'style' && element.textContent) {
        const css = this.#style(element.textContent, address);
        work.push(css.then((text) => (element.textContent = text)));
      }
    }
    await Promise.all(work);
    return { page, error };
  }

  /** The text of a style sheet, with the addresses given by `address`. */
  async #style(
    css: string,
    address: (href: string, isImport: boolean) => Promise<string | null>,
  ): Promise<string> {
    const places =
      /(@import\s+)?(?:url\(\s*(?:"([^"]*)"|'([^']*)'|([^"')\s]*))\s*\)|(?<=@import\s+)(?:"([^"]*)"|'([^']*)'))/gi;
    const found = [...css.matchAll(places)];
    const urls = await Promise.all(
      found.map((one) => {
        const href = one.slice(2).find((text) => text !== undefined) ?? '';
        const isImport = one[1] !== undefined || !/^url/i.test(one[0]);
        return /^(#|data:)|^$/i.test(href) ? null : address(href, isImport);
      }),
    );
    let text = '';
    let end = 0;
    found.forEach((one, n) => {
      const url = urls[n];
      if (url === null) return;
      text += `${css.slice(end, one.index)}${one[1] ?? ''}url("${url || 'data:,'}")`;
      end = one.index + one[0].length;
    });
    return text + css.slice(end);
  }

  /** The address of a file for the browser, or null if the book does not have it. */
  async #address(href: string, from: string, uses: Set<string>): Promise<string | null> {
    if (href.startsWith('#')) return null;
    const at = nameOf(href, from);
    if (!at || !this.#archive.has(at.name) || extension(at.name) in PAGES) return null;
    uses.add(at.name);
    let making = this.#made.get(at.name);
    if (!making) {
      making = this.#make(at.name, { left: MAX_IMPORTS });
      this.#made.set(at.name, making);
      const forget = () => {
        if (this.#made.get(at.name) === making) this.#made.delete(at.name);
      };
      making.catch(forget);
    }
    return (await making).url + at.hash;
  }

  async #make(name: string, imports: { left: number }): Promise<Made> {
    const content = await this.#archive.read(name);
    const type = TYPES[extension(name)] ?? this.#typeOf(name);
    const made: Made = { url: '', urls: [], needs: [] };
    let part: BlobPart = content;
    if (type === 'text/css') {
      const needs = new Set<string>();
      try {
        part = await this.#style(new TextDecoder().decode(content), async (href, isImport) => {
          if (!isImport) return this.#address(href, pathOf(name), needs);
          // Each one is made again for the one that asks for it. Two that ask for each other
          // would otherwise wait for ever.
          const at = nameOf(href, pathOf(name));
          if (!at || !this.#archive.has(at.name)) return null;
          if (imports.left-- <= 0) return '';
          const other = await this.#make(at.name, imports);
          made.urls.push(...other.urls);
          other.needs.forEach((need) => needs.add(need));
          return other.url;
        });
      } catch (e) {
        made.urls.forEach((url) => URL.revokeObjectURL(url));
        throw e;
      }
      made.needs = [...needs];
    }
    made.url = URL.createObjectURL(new Blob([part], { type }));
    made.urls.push(made.url);
    return made;
  }

  #typeOf(name: string): string {
    const items = Object.values(this.#book.packaging?.manifest ?? {});
    const item = items.find(({ href }) => name.endsWith(nameOf(href, '/')?.name ?? '\0'));
    // Never a page: it would have the rights of this one.
    return item && /^(image|font|audio|video|application\/(x-)?font)/.test(item.type)
      ? item.type
      : item?.type === 'text/css'
        ? 'text/css'
        : '';
  }
}
