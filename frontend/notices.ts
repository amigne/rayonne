/**
 * Licences and copyrights of what others wrote and Rayonne distributes. Vite writes those of
 * the interface to `notices.txt`, from the modules that it really puts there. Run on its own,
 * this file makes those of the server, from what `cargo metadata` prints:
 *
 *     cargo metadata --format-version 1 --locked --filter-platform TARGET | node notices.ts
 *
 * Both fail for a licence that is not accepted, and for a package without any text.
 */
import { existsSync, readdirSync, readFileSync, realpathSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Plugin } from 'vite';

/** Those that allow what Rayonne does with its own licence, AGPL-3.0-or-later. */
const ACCEPTED = new Set([
  '0BSD',
  'Apache-2.0',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'BSL-1.0',
  'bzip2-1.0.6',
  'CC0-1.0',
  'CDLA-Permissive-2.0',
  'ISC',
  'MIT',
  'MIT-0',
  'Unicode-3.0',
  'Unlicense',
  'Zlib',
]);

/** Texts of the packages that come without theirs. */
const ADDED = join(dirname(fileURLToPath(import.meta.url)), 'licenses');

export interface Package {
  name: string;
  version: string;
  license?: string | null;
  /** Its folder, or its text. */
  folder: string;
  text?: string;
}

/** Whether an SPDX expression can be followed with accepted licences only. */
export function isAccepted(expression: string | null | undefined): boolean {
  // Older packages write `/` instead of `OR`.
  const words = (expression ?? '').replaceAll('/', ' OR ').match(/[()]|[^\s()]+/g) ?? [];
  const one = (): boolean => {
    const word = words.shift();
    if (word === '(') {
      const inside = any();
      return words.shift() === ')' && inside;
    }
    // An exception only gives more rights.
    if (words[0] === 'WITH') words.splice(0, 2);
    return word !== undefined && ACCEPTED.has(word);
  };
  const all = (): boolean => {
    let result = one();
    while (words[0] === 'AND') {
      words.shift();
      result = one() && result;
    }
    return result;
  };
  const any = (): boolean => {
    let result = all();
    while (words[0] === 'OR') {
      words.shift();
      result = all() || result;
    }
    return result;
  };
  return any() && words.length === 0;
}

const isNotice = (name: string) => /^(un)?licen[cs]e|^copying|^copyright|^notice/i.test(name);

/** The texts of a package, also those of the folders that it has from others. */
function texts({ name, folder, text }: Package): string[] {
  if (text) return [text];
  const read = (path: string, inside = false) =>
    readdirSync(path, { withFileTypes: true })
      .filter((file) => file.isFile() && (inside || isNotice(file.name)))
      .map((file) => readFileSync(join(path, file.name), 'utf-8'));
  const below = readdirSync(folder, { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && entry.name !== 'node_modules')
    .flatMap((entry) => read(join(folder, entry.name), isNotice(entry.name)));
  const found = [...read(folder), ...below];
  if (found.length > 0) return found;
  // `rten-simd` comes from the same place as `rten`.
  const added = [name, name.split('-')[0]].map((known) => join(ADDED, `${known}.txt`));
  return added
    .filter(existsSync)
    .slice(0, 1)
    .map((path) => readFileSync(path, 'utf-8'));
}

/** All the notices, each text once with the packages that have it. */
export function notices(packages: Package[]): string {
  // Those whose text is given here were chosen one by one.
  const wrong = packages.filter(({ license, text }) => !text && !isAccepted(license));
  if (wrong.length > 0) {
    const list = wrong.map(({ name, license }) => `${name} (${license ?? 'none'})`);
    throw new Error(`licences that are not accepted: ${list.join(', ')}`);
  }
  const missing: string[] = [];
  const byText = new Map<string, string[]>();
  for (const item of packages) {
    const found = texts(item);
    if (found.length === 0) missing.push(item.name);
    const label = `${item.name} ${item.version} (${item.license})`;
    for (const text of new Set(found.map((text) => text.replaceAll('\r', '').trim()))) {
      byText.set(text, [...(byText.get(text) ?? []), label]);
    }
  }
  if (missing.length > 0) {
    const list = missing.join(', ');
    throw new Error(`no text of the licence, add it to frontend/licenses: ${list}`);
  }
  const line = '='.repeat(80);
  return [...byText]
    .map(([text, labels]) => `${line}\n${[...new Set(labels)].sort().join('\n')}\n\n${text}\n`)
    .sort()
    .join('\n');
}

interface Metadata {
  packages: {
    id: string;
    name: string;
    version: string;
    license: string | null;
    manifest_path: string;
  }[];
  resolve: {
    root: string;
    nodes: { id: string; deps: { pkg: string; dep_kinds: { kind: string | null }[] }[] }[];
  };
}

/** The packages of the server, without those that only build or test it. */
export function packagesOfServer({ packages, resolve }: Metadata): Package[] {
  const nodes = new Map(resolve.nodes.map((node) => [node.id, node.deps]));
  const reached = new Set([resolve.root]);
  for (const id of reached) {
    for (const { pkg, dep_kinds } of nodes.get(id) ?? []) {
      if (dep_kinds.some(({ kind }) => kind === null)) reached.add(pkg);
    }
  }
  reached.delete(resolve.root);
  return packages
    .filter(({ id }) => reached.has(id))
    .map(({ name, version, license, manifest_path }) => {
      return { name, version, license, folder: dirname(manifest_path) };
    });
}

/** The package that a file of `node_modules` belongs to. */
export function packageOf(file: string): Package | undefined {
  const found = /^.*\/node_modules\/(?:@[^/]+\/)?[^/]+/.exec(file);
  if (!found) return undefined;
  const folder = found[0];
  const { name, version, license } = JSON.parse(
    readFileSync(join(folder, 'package.json'), 'utf-8'),
  ) as Package;
  return { name, version, license, folder };
}

/** What the image has besides the packages. */
export function others(): Package[] {
  const added = (file: string) => readFileSync(join(ADDED, file), 'utf-8');
  const apache = { license: 'Apache-2.0', folder: '' };
  const text = (by: string) => `${by}\n\n${added('Apache-2.0.txt')}`;
  return [
    {
      name: 'PP-OCRv6_small_det_onnx, PP-OCRv6_small_rec_onnx',
      version: 'https://huggingface.co/PaddlePaddle',
      text: text('Models that read pages, by the authors of PaddlePaddle'),
      ...apache,
    },
    {
      name: 'pdf.ttf, as invisible.ttf',
      version: 'https://github.com/tesseract-ocr/tesseract',
      text: text('Font without any drawing, by the authors of Tesseract'),
      ...apache,
    },
    {
      name: 'metadata_sqlite.sql and backend.py, as calibre_schema.sql and calibre_custom_column.sql',
      version: 'https://calibre-ebook.com',
      license: 'GPL-3.0-only',
      text: `Tables of the libraries of Calibre\nCopyright (C) 2008 Kovid Goyal <kovid@kovidgoyal.net>\n\n${added('GPL-3.0.txt')}`,
      folder: '',
    },
    {
      name: 'iso-codes, in languages.tsv',
      version: 'https://salsa.debian.org/iso-codes-team/iso-codes',
      license: 'LGPL-2.1-or-later',
      text: `Codes and names of languages, by the authors of iso-codes\n\n${added('LGPL-2.1.txt')}`,
      folder: '',
    },
    {
      name: 'Unicode CLDR, in languages.tsv',
      version: 'https://cldr.unicode.org',
      license: 'Unicode-3.0',
      text: `Usual names of languages\n\n${added('Unicode-3.0.txt')}`,
      folder: '',
    },
  ];
}

/**
 * These packages and all those that they need: some are published with a copy of others inside.
 * pnpm puts links to what a package needs next to it.
 */
export function withNeeded(packages: Package[]): Package[] {
  const all = new Map(packages.map((item) => [item.folder, item]));
  for (const { name, folder } of all.values()) {
    // Only its compiler needs others, and stays out of the interface.
    if (name === 'svelte') continue;
    const { dependencies = {} } = JSON.parse(
      readFileSync(join(folder, 'package.json'), 'utf-8'),
    ) as { dependencies?: Record<string, string> };
    // Types have no code.
    const code = Object.keys(dependencies).filter((needed) => !needed.startsWith('@types/'));
    for (const needed of code) {
      const place = realpathSync(join(folder.slice(0, -name.length), needed));
      const item = packageOf(join(place, 'package.json'));
      if (item && !all.has(place)) all.set(place, item);
    }
  }
  return [...all.values()];
}

/** Writes `notices.txt` next to the interface. */
export function noticesOfInterface(): Plugin {
  return {
    name: 'notices',
    apply: 'build',
    generateBundle(_, bundle) {
      const packages = new Map<string, Package>();
      for (const chunk of Object.values(bundle)) {
        const files = chunk.type === 'chunk' ? Object.keys(chunk.modules) : chunk.originalFileNames;
        for (const name of files) {
          // Rollup marks those that it changes with a zero.
          const file = name.replace(/^\0/, '');
          const item = packageOf(file.startsWith('/') ? file : join(process.cwd(), file));
          if (item) packages.set(item.folder, item);
        }
      }
      const source =
        // Tells browsers that this is UTF-8.
        '\ufeffWhat others wrote in the web interface of Rayonne, with their licences.\n\n' +
        notices(withNeeded([...packages.values()]));
      this.emitFile({ type: 'asset', fileName: 'notices.txt', source });
    },
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const metadata = JSON.parse(readFileSync(0, 'utf-8')) as Metadata;
  console.log('What others wrote in the server of Rayonne, with their licences.\n');
  console.log(notices([...packagesOfServer(metadata), ...others()]));
}
