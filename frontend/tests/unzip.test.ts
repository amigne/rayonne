import { deflateRawSync } from 'node:zlib';
import { expect, it, vi } from 'vitest';
import { zip } from '../e2e/books';
import type { PartialFile } from '../src/lib/remote';
import { NotReadable, openZip } from '../src/lib/unzip';

/** An archive, and the parts of it that were asked for. */
function file(bytes: Uint8Array): { file: PartialFile; asked: [number, number][] } {
  const asked: [number, number][] = [];
  const read = vi.fn(async (begin: number, end: number) => {
    asked.push([begin, end]);
    return Uint8Array.from(bytes.subarray(begin, end)).buffer;
  });
  return { file: { size: bytes.length, read }, asked };
}
const text = (bytes: Uint8Array): string => new TextDecoder().decode(bytes);

/** The same archive with one file, compressed. */
function packed(content: Buffer, size = content.length): Buffer {
  const data = deflateRawSync(content);
  const archive = zip([['a', data]]);
  const at = archive.indexOf('PK\x01\x02');
  archive.writeUInt16LE(8, at + 10);
  archive.writeUInt32LE(size, at + 24);
  return archive;
}

it('reads files that are stored or compressed', async () => {
  const stored = await openZip(
    file(
      zip([
        ['é/a.txt', 'one'],
        ['b', 'two'],
      ]),
    ).file,
  );
  expect([stored.has('é/a.txt'), stored.has('c')]).toEqual([true, false]);
  expect(await Promise.all(['é/a.txt', 'b'].map((n) => stored.read(n).then(text)))).toEqual([
    'one',
    'two',
  ]);
  const long = Buffer.from('All happy families are alike. '.repeat(20_000));
  const archive = await openZip(file(packed(long)).file);
  expect(text(await archive.read('a'))).toBe(long.toString());
});

it('finds an archive behind other bytes, and before a comment', async () => {
  const plain = zip([['a', 'one']]);
  plain.writeUInt16LE(4, plain.length - 2);
  const archive = await openZip(
    file(Buffer.concat([Buffer.from('before'), plain, Buffer.from('note')])).file,
  );
  expect(text(await archive.read('a'))).toBe('one');
});

it('asks for neighbours together, and for no more', async () => {
  const far = Buffer.alloc(3 << 20);
  const { file: large, asked } = file(
    zip([
      ['a', 'one'],
      ['b', 'two'],
      ['far', far],
      ['c', 'three'],
    ]),
  );
  const archive = await openZip(large);
  asked.length = 0;
  await Promise.all(['c', 'a', 'b'].map((name) => archive.read(name)));
  expect(asked).toHaveLength(2);
  expect(asked.reduce((sum, [begin, end]) => sum + end - begin, 0)).toBeLessThan(500);
});

it('reads the larger fields of ZIP64', async () => {
  const plain = zip([['a', 'one']]);
  const at = plain.indexOf('PK\x01\x02');
  const end = plain.length - 22;
  const table = Buffer.from(plain.subarray(at, end));
  table.writeUInt32LE(0xffffffff, 42);
  table.writeUInt16LE(12, 30);
  const extra = Buffer.from('0100080000000000000000000000'.slice(0, 24), 'hex');
  const record = Buffer.alloc(56);
  record.writeUInt32LE(0x06064b50, 0);
  record.writeBigUInt64LE(1n, 32);
  record.writeBigUInt64LE(BigInt(table.length + extra.length), 40);
  record.writeBigUInt64LE(BigInt(at), 48);
  const locator = Buffer.alloc(20);
  locator.writeUInt32LE(0x07064b50, 0);
  locator.writeBigUInt64LE(BigInt(at + table.length + extra.length), 8);
  const last = Buffer.from(plain.subarray(end));
  last.fill(0xff, 8, 20);
  const whole = Buffer.concat([plain.subarray(0, at), table, extra, record, locator, last]);
  const archive = await openZip(file(whole).file);
  expect(text(await archive.read('a'))).toBe('one');
});

it('refuses a file that is not the size that it says', async () => {
  const content = Buffer.from('x'.repeat(5000));
  for (const size of [10, 4999, 5001]) {
    const archive = await openZip(file(packed(content, size)).file);
    await expect(archive.read('a')).rejects.toThrow();
  }
});

it('leaves to others what is not an archive, or a damaged one', async () => {
  const plain = zip([
    ['a', 'one'],
    ['b', 'two'],
  ]);
  const cut = plain.subarray(0, plain.length - 30);
  const wrong = Buffer.from(plain);
  wrong.writeUInt32LE(0xfffffff0, plain.length - 10);
  for (const bytes of [Buffer.from('a book'), Buffer.alloc(0), cut, wrong]) {
    await expect(openZip(file(bytes).file)).rejects.toBeInstanceOf(NotReadable);
  }
});
