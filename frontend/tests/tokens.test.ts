import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const source = join(import.meta.dirname, '../src');
const app = readFileSync(join(source, 'app.css'), 'utf-8').replace(/\/\*[^]*?\*\//g, '');
const [tokens, ...rest] = app.split(/^(?=\* \{)/m);

const styles: [string, string][] = [
  ['app.css', rest.join('')],
  ...readdirSync(source, { recursive: true, encoding: 'utf-8' })
    .filter((name) => name.endsWith('.svelte'))
    .map((name): [string, string] => {
      const text = readFileSync(join(source, name), 'utf-8');
      const style = /<style>([^]*)<\/style>/.exec(text)?.[1] ?? '';
      return [name, style.replace(/\/\*[^]*?\*\//g, '')];
    }),
];

/** `[property, value]` of each declaration. */
const declarations = (style: string): [string, string][] =>
  [...style.matchAll(/([\w-]+):\s*([^:;{}]+);/g)].map((match) => [match[1], match[2]]);

describe('styles', () => {
  it.each(styles)('%s takes its values from the design tokens', (_, style) => {
    const own = declarations(style).filter(([property, value]) => {
      if (/#[0-9a-f]{3,8}\b|\brgba?\(|\bhsla?\(/i.test(value)) return true;
      // A token always exists, so another value would only hide a mistake.
      if (/var\(--[\w-]+,/.test(value)) return true;
      if (/^(font-size|(row-|column-)?gap|padding|margin)/.test(property))
        return /\d(px|rem)/.test(value) && !value.startsWith('calc(');
      if (property === 'font-weight') return /\d/.test(value);
      return false;
    });
    expect(own).toEqual([]);
  });

  it('only use tokens that exist', () => {
    const known = new Set([...tokens.matchAll(/(--[\w-]+):/g)].map((match) => match[1]));
    const missing = styles.flatMap(([name, style]) => {
      // Some are set by the component itself, from what it measures.
      const set = name === 'app.css' ? style : readFileSync(join(source, name), 'utf-8');
      const local = new Set([...set.matchAll(/(--[\w-]+)[:=]/g)].map((match) => match[1]));
      return [...style.matchAll(/var\((--[\w-]+)/g)]
        .map((match) => match[1])
        .filter((token) => !known.has(token) && !local.has(token))
        .map((token) => `${name}: ${token}`);
    });
    expect([...new Set(missing)]).toEqual([]);
  });
});

type Theme = Map<string, string>;

function theme(css: string): Theme {
  return new Map([...css.matchAll(/(--[\w-]+):\s*([^;]+);/g)].map((match) => [match[1], match[2]]));
}

const [light, dark] = tokens.split(":root[data-theme='dark']").map(theme);

/** See https://www.w3.org/TR/WCAG22/#dfn-relative-luminance */
function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const part = parseInt(hex.slice(at, at + 2), 16) / 255;
    return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(one: string, other: string): number {
  const [high, low] = [luminance(one), luminance(other)].sort((a, b) => b - a);
  return (high + 0.05) / (low + 0.05);
}

describe.each([
  ['light', light],
  ['dark', new Map([...light, ...dark])],
])('the %s theme', (_, colors) => {
  const surfaces = ['--bg', '--surface', '--surface-2', '--accent-weak'];
  const texts = ['--ink', '--muted', '--accent', '--danger', '--success', '--warning'];
  const pairs = [
    ...texts.flatMap((text) => surfaces.map((surface) => [text, surface])),
    ['--ink', '--surface-3'],
    ['--muted', '--surface-3'],
    ['--accent-ink', '--accent'],
    ['--accent-ink', '--danger'],
  ];
  it.each(pairs)('has %s readable on %s', (text, surface) => {
    // WCAG AA, for text of any size.
    expect(contrast(colors.get(text)!, colors.get(surface)!)).toBeGreaterThanOrEqual(4.5);
  });

  it.each(['--faint', '--star'])('has %s visible', (drawing) => {
    // Enough for icons.
    for (const surface of ['--bg', '--surface']) {
      expect(contrast(colors.get(drawing)!, colors.get(surface)!)).toBeGreaterThanOrEqual(3);
    }
  });
});
