import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';
import { messages, type Locale } from '../src/lib/i18n';

const root = join(__dirname, '../..');
const users = join(root, 'docs/users');
const read = (path: string) => readFileSync(path, 'utf-8');
const pages = (locale: Locale) =>
  readdirSync(join(users, locale))
    .filter((name) => name.endsWith('.md'))
    .sort();

/** Without the blocks of code. */
const prose = (text: string) =>
  text.replace(/^ *```[\s\S]*?^ *```$/gm, '').replace(/`[^`]*`/g, '``');

/** Anchors of the titles, as GitHub makes them. */
const anchors = (text: string) =>
  [...text.replace(/^ *```[\s\S]*?^ *```$/gm, '').matchAll(/^#+ (.*)$/gm)].map(([, title]) =>
    title
      .toLowerCase()
      .replace(/[^\p{L}\p{N}\s_-]/gu, '')
      .replace(/ /g, '-'),
  );

/** What a page is made of, whatever its language. */
function shape(text: string) {
  const count = (pattern: RegExp) => (text.match(pattern) ?? []).length;
  return {
    titles: (text.match(/^#+ /gm) ?? []).join(''),
    code: count(/^ *```/gm),
    rows: count(/^\|/gm),
    steps: count(/^ *\d+\. /gm),
    items: count(/^ *- /gm),
    links: count(/\]\(/g),
    images: count(/!\[/g),
    labels: count(/\*\*[^*]+\*\*/g),
  };
}

/** Words in bold that are not in the interface. */
const EMPHASIS = [
  /^(EPUB (et|and) PDF|PDF|Bandes dessinées|Comics|Open Library|Google Books)$/,
  /^(et|and|la même|the same one|séparément|apart from them)$/,
  /^(Cela supprime définitivement|This deletes all its books)/,
  /^(ne le faites jamais|never do it) /,
  /^(Gardez une copie de|Keep a copy of) ``/,
];

describe('the documentation for users', () => {
  it('has the same pages in both languages, made the same way', () => {
    expect(pages('fr')).toEqual(pages('en'));
    for (const page of pages('fr')) {
      const [fr, en] = (['fr', 'en'] as const).map((l) => shape(read(join(users, l, page))));
      expect(fr, page).toEqual(en);
    }
  });

  it.each(['fr', 'en'] as const)('gives the names that the interface has: %s', (locale) => {
    const labels = new Set(
      Object.values(messages[locale]).map((text) =>
        text.replace(/[\s:]+$/, '').replace(/\s+/g, ' '),
      ),
    );
    const unknown = pages(locale).flatMap((page) =>
      [...prose(read(join(users, locale, page))).matchAll(/\*\*([^*]+)\*\*/g)]
        .map(([, bold]) => bold.replace(/\s+/g, ' '))
        .filter((bold) => !labels.has(bold) && !EMPHASIS.some((known) => known.test(bold)))
        .map((bold) => `${page}: ${bold}`),
    );
    expect(unknown).toEqual([]);
  });

  it('shows each of its illustrations, which both languages have', () => {
    const images = (locale: Locale) => readdirSync(join(users, locale, 'images')).sort();
    expect(images('fr')).toEqual(images('en'));
    for (const locale of ['fr', 'en'] as const) {
      const text = pages(locale).map((page) => read(join(users, locale, page)));
      const unused = images(locale).filter((name) => !text.join().includes(`(images/${name})`));
      expect(unused).toEqual([]);
    }
  });

  it('is linked from its first page', () => {
    for (const locale of ['fr', 'en'] as const) {
      const index = read(join(users, locale, 'README.md'));
      const missing = pages(locale).filter((p) => p !== 'README.md' && !index.includes(`(${p})`));
      expect(missing).toEqual([]);
    }
  });
});

it('no link of the documentation is broken, and images have a text', () => {
  const files = readdirSync(join(root, 'docs'), { recursive: true, encoding: 'utf-8' })
    .filter((name) => name.endsWith('.md'))
    .map((name) => join(root, 'docs', name))
    .concat(['README.md', 'AGENTS.md', 'CHANGELOG.md'].map((name) => join(root, name)));
  const broken: string[] = [];
  for (const file of files) {
    const links = prose(read(file)).matchAll(/(!?)\[([^\]]*)\]\(([^)\s]+)\)/g);
    for (const [link, image, text, target] of links) {
      if (/^https?:/.test(target)) continue;
      const [path, anchor] = target.split('#');
      const to = path ? join(dirname(file), path) : file;
      const found = existsSync(to) && (!anchor || anchors(read(to)).includes(anchor));
      if (!found || (image && text.length < 10)) broken.push(`${relative(root, file)}: ${link}`);
    }
  }
  expect(broken).toEqual([]);
});

it('Docker Compose passes all the settings of the documentation', () => {
  const settings = (text: string) => new Set(text.match(/RAYONNE_[A-Z0-9_]*[A-Z0-9]/g) ?? []);
  const compose = settings(read(join(root, 'docker-compose.yml')));
  // The image has its own folders.
  const inside = ['RAYONNE_STATIC_DIR', 'RAYONNE_PPOCR_DIR'];
  const missing = [...settings(read(join(root, '.env.example')))].filter(
    (name) => !compose.has(name) && !inside.includes(name),
  );
  expect(missing).toEqual([]);
});
