import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { isAccepted, notices, others, packageOf, packagesOfServer, withNeeded } from '../notices';

let dir: string;
beforeEach(() => (dir = mkdtempSync(join(tmpdir(), 'rayonne-notices-'))));
afterEach(() => rmSync(dir, { recursive: true }));

/** A package with these files. */
function make(name: string, license: string | null, files: Record<string, string>) {
  const folder = join(dir, 'node_modules', name);
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(join(folder, file, '..'), { recursive: true });
    writeFileSync(join(folder, file), text);
  }
  return { name, version: '1.0.0', license, folder };
}

describe('the notices of what others wrote', () => {
  it.each([
    ['MIT', true],
    ['MIT/Apache-2.0', true],
    ['GPL-2.0-only OR MIT', true],
    ['(MIT OR GPL-2.0-only) AND Unicode-3.0', true],
    ['Apache-2.0 WITH LLVM-exception', true],
    ['MIT AND GPL-2.0-only', false],
    ['MIT AND (GPL-2.0-only OR SSPL-1.0)', false],
    ['GPL-2.0-only AND MIT', false],
    ['SEE LICENSE IN LICENSE', false],
    ['MIT something', false],
    ['(MIT', false],
    ['', false],
    [null, false],
  ])('accept a licence or not: %s', (expression, expected) => {
    expect(isAccepted(expression)).toBe(expected);
  });

  it('have what is not a package', () => {
    const text = notices(others());
    for (const file of ['PP-OCRv6', 'calibre_schema.sql', 'languages.tsv', 'Kovid Goyal'])
      expect(text).toContain(file);
  });

  it('have each text once, with the packages that share it', () => {
    const text = notices([
      make('one', 'MIT', { LICENSE: 'Copyright A\n', 'src/index.js': 'code' }),
      make('two', 'MIT', { 'licence.md': 'Copyright A\r\n', 'fonts/LICENSE_FONT': 'Copyright B' }),
      make('three', 'ISC', { 'LICENSES/ISC.txt': 'Copyright C' }),
    ]);
    expect(text.match(/Copyright A/g)).toHaveLength(1);
    expect(text).toContain('one 1.0.0 (MIT)\ntwo 1.0.0 (MIT)\n\nCopyright A');
    expect(text).toContain('two 1.0.0 (MIT)\n\nCopyright B');
    expect(text).toContain('three 1.0.0 (ISC)\n\nCopyright C');
    expect(text).not.toContain('code');
  });

  it('refuse a package without an accepted licence, or without its text', () => {
    const files = { 'package.json': '{}' };
    expect(() => notices([make('closed', 'SSPL-1.0', files)])).toThrow('closed (SSPL-1.0)');
    expect(() => notices([make('unknown', null, files)])).toThrow('unknown (none)');
    expect(() => notices([make('silent', 'MIT', files)])).toThrow('frontend/licenses: silent');
    // This text is in `licenses/`.
    expect(notices([make('rten-simd', 'MIT', files)])).toContain('RTen');
  });

  it('find the package of a file', () => {
    const { folder } = make('@scope/name', null, {
      'package.json': '{"name":"@scope/name","version":"2.0.0","license":"MIT"}',
    });
    const found = packageOf(join(folder, 'lib/index.js?commonjs-module'));
    expect(found).toEqual({ name: '@scope/name', version: '2.0.0', license: 'MIT', folder });
    expect(packageOf('/src/main.ts')).toBeUndefined();
  });

  it('count what a package needs, which it can have a copy of', () => {
    const json = (name: string, needs: string[]) => ({
      'package.json': JSON.stringify({
        ...{ name, version: '1.0.0', license: 'MIT' },
        dependencies: Object.fromEntries(needs.map((needed) => [needed, '^1.0.0'])),
      }),
    });
    const first = make('@scope/zip', 'MIT', json('@scope/zip', ['inflate']));
    make('inflate', 'MIT', json('inflate', ['@scope/zip', 'tables']));
    make('tables', 'MIT', json('tables', []));
    make('other', 'MIT', json('other', []));
    const names = withNeeded([first]).map(({ name }) => name);
    expect(names).toEqual(['@scope/zip', 'inflate', 'tables']);
  });

  it('leave out what only builds or tests the server', () => {
    const item = (name: string) => {
      return { id: name, name, version: '1', license: 'MIT', manifest_path: `/${name}/Cargo.toml` };
    };
    const on = (pkg: string, kind: string | null) => ({ pkg, dep_kinds: [{ kind }] });
    const packages = packagesOfServer({
      packages: ['server', 'web', 'http', 'tests', 'compiler'].map(item),
      resolve: {
        root: 'server',
        nodes: [
          { id: 'server', deps: [on('web', null), on('tests', 'dev'), on('compiler', 'build')] },
          { id: 'web', deps: [on('http', null)] },
          { id: 'http', deps: [on('web', null)] },
        ],
      },
    });
    expect(packages.map(({ name, folder }) => [name, folder])).toEqual([
      ['web', '/web'],
      ['http', '/http'],
    ]);
  });
});
