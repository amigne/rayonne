// Reads the files of a ZIP archive one by one, without the rest of the archive.

import type { PartialFile } from './remote';

/** The archive is not one that this module can read. Others may. */
export class NotReadable extends Error {}

/** Files taken out of an archive. */
export interface Archive {
  has(name: string): boolean;
  read(name: string): Promise<Uint8Array<ArrayBuffer>>;
}

interface Entry {
  /** Where its header is, and where what follows it starts. */
  begin: number;
  end: number;
  packed: number;
  size: number;
  isPacked: boolean;
}

interface Asked {
  begin: number;
  end: number;
  done: (bytes: Uint8Array<ArrayBuffer>) => void;
  failed: (reason: unknown) => void;
}

/** The end of the archive, with the longest comment that it can have. */
const TAIL = 65_557;
const MAX_TABLE = 32 << 20;
/** Largest file that is unpacked: it is held in memory. */
const MAX_FILE = 256 << 20;
/** Two files with less than this between them are asked for together. */
const GAP = 64 << 10;
/** A longer request would be lost whole when the connection is cut. */
const MAX_REQUEST = 2 << 20;
const MAX_REQUESTS = 4;

const damaged = (): Error => new NotReadable('the archive is damaged');

/** Whether the browser can unpack a file by itself. */
function canUnpack(): boolean {
  try {
    return Boolean(new DecompressionStream('deflate-raw'));
  } catch {
    return false;
  }
}

/** Reads the table of an archive. Refuses with `NotReadable` one that has none. */
export async function openZip(file: PartialFile): Promise<Archive> {
  if (!canUnpack()) throw new NotReadable('the browser cannot unpack it');
  const tailStart = Math.max(0, file.size - TAIL);
  const tail = new DataView(await file.read(tailStart, file.size));
  const { begin, size, count, shift } = await findTable(file, tail, tailStart);
  if (size > MAX_TABLE || begin < 0 || begin + size > file.size) throw damaged();
  const table =
    begin >= tailStart
      ? tail.buffer.slice(begin - tailStart, begin - tailStart + size)
      : await file.read(begin, begin + size);
  return new Zip(file, readTable(new DataView(table), count, begin, shift));
}

const whole = (view: DataView, at: number): number => {
  const value = view.getBigUint64(at, true);
  if (value > BigInt(Number.MAX_SAFE_INTEGER)) throw damaged();
  return Number(value);
};

interface Table {
  begin: number;
  size: number;
  count: number;
  /** What was put before the archive, which its addresses do not count. */
  shift: number;
}

async function findTable(file: PartialFile, tail: DataView, tailStart: number): Promise<Table> {
  for (let at = tail.byteLength - 22; at >= 0; at--) {
    if (tail.getUint32(at, true) !== 0x06054b50) continue;
    if (at + 22 + tail.getUint16(at + 20, true) > tail.byteLength) continue;
    let end = tailStart + at;
    let [count, size, begin] = [
      tail.getUint16(at + 10, true),
      tail.getUint32(at + 12, true),
      tail.getUint32(at + 16, true),
    ];
    // Larger than what these fields can hold: another record, before, has the right ones.
    if (at >= 20 && tail.getUint32(at - 20, true) === 0x07064b50) {
      const place = whole(tail, at - 12);
      if (place + 56 > file.size) throw damaged();
      const record = new DataView(await file.read(place, place + 56));
      if (record.getUint32(0, true) !== 0x06064b50) throw damaged();
      [count, size, begin] = [whole(record, 32), whole(record, 40), whole(record, 48)];
      end = place;
    }
    return { begin: end - size, size, count, shift: end - size - begin };
  }
  throw damaged();
}

function readTable(
  table: DataView<ArrayBuffer>,
  count: number,
  tableBegin: number,
  shift: number,
): Map<string, Entry> {
  const entries = new Map<string, Entry>();
  const all: Entry[] = [];
  let at = 0;
  for (let n = 0; n < count; n++) {
    if (at + 46 > table.byteLength || table.getUint32(at, true) !== 0x02014b50) throw damaged();
    const [flags, method] = [table.getUint16(at + 8, true), table.getUint16(at + 10, true)];
    const [nameLength, extraLength, commentLength] = [28, 30, 32].map((field) =>
      table.getUint16(at + field, true),
    );
    const next = at + 46 + nameLength + extraLength + commentLength;
    if (next > table.byteLength) throw damaged();
    const name = new TextDecoder().decode(new Uint8Array(table.buffer, at + 46, nameLength));
    let [packed, size, begin] = [20, 24, 42].map((field) => table.getUint32(at + field, true));

    // The fields that are too small for their value have it here, in this order.
    const extraEnd = at + 46 + nameLength + extraLength;
    for (let extra = at + 46 + nameLength; extra + 4 <= extraEnd;) {
      const length = table.getUint16(extra + 2, true);
      if (table.getUint16(extra, true) === 1) {
        let field = extra + 4;
        const large = (value: number): number => {
          if (value !== 0xffffffff) return value;
          if (field + 8 > Math.min(extraEnd, extra + 4 + length)) throw damaged();
          field += 8;
          return whole(table, field - 8);
        };
        size = large(size);
        packed = large(packed);
        begin = large(begin);
      }
      extra += 4 + length;
    }

    const entry = { begin: begin + shift, end: tableBegin, packed, size, isPacked: method === 8 };
    if (entry.begin < 0 || entry.begin + 30 + packed > tableBegin) throw damaged();
    all.push(entry);
    // One that is encrypted, or packed in a rare way, is as if it were missing.
    if (!(flags & 1) && (method === 0 || method === 8)) entries.set(name, entry);
    at = next;
  }
  all.sort((a, b) => a.begin - b.begin);
  for (let n = 1; n < all.length; n++) all[n - 1].end = all[n].begin;
  return entries;
}

class Zip implements Archive {
  #file: PartialFile;
  #entries: Map<string, Entry>;
  #asked: Asked[] = [];
  #requests = 0;
  #waiting: Asked[][] = [];

  constructor(file: PartialFile, entries: Map<string, Entry>) {
    this.#file = file;
    this.#entries = entries;
  }

  has(name: string): boolean {
    return this.#entries.has(name);
  }

  async read(name: string): Promise<Uint8Array<ArrayBuffer>> {
    const entry = this.#entries.get(name);
    if (!entry) throw new Error(`not in the archive: ${name}`);
    const { begin, end, packed, size } = entry;
    if (size > MAX_FILE || packed > size + (size >> 6) + 1024) throw new Error('too large');
    const bytes = await this.#ask(begin, end);
    const head = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    if (bytes.length < 30 || head.getUint32(0, true) !== 0x04034b50) throw damaged();
    const start = 30 + head.getUint16(26, true) + head.getUint16(28, true);
    if (start + packed > bytes.length) throw damaged();
    const data = bytes.subarray(start, start + packed);
    if (entry.isPacked) return unpack(data, size);
    if (packed !== size) throw damaged();
    // What came with it is not kept in memory.
    return data.slice();
  }

  /** Those asked for at the same moment are fetched together when they are neighbours. */
  #ask(begin: number, end: number): Promise<Uint8Array<ArrayBuffer>> {
    return new Promise((done, failed) => {
      this.#asked.push({ begin, end, done, failed });
      if (this.#asked.length === 1) setTimeout(() => this.#group());
    });
  }

  #group(): void {
    const asked = this.#asked.sort((a, b) => a.begin - b.begin);
    this.#asked = [];
    let group: Asked[] = [];
    let end = 0;
    for (const one of asked) {
      const isNear =
        group.length > 0 && one.begin - end <= GAP && one.end - group[0].begin <= MAX_REQUEST;
      if (!isNear) this.#waiting.push((group = []));
      group.push(one);
      end = Math.max(isNear ? end : 0, one.end);
    }
    this.#next();
  }

  #next(): void {
    while (this.#requests < MAX_REQUESTS && this.#waiting.length) {
      this.#requests++;
      void this.#fetch(this.#waiting.shift()!).finally(() => {
        this.#requests--;
        this.#next();
      });
    }
  }

  async #fetch(group: Asked[]): Promise<void> {
    const begin = group[0].begin;
    try {
      const bytes = await this.#file.read(begin, Math.max(...group.map(({ end }) => end)));
      for (const one of group) {
        one.done(new Uint8Array(bytes, one.begin - begin, one.end - one.begin));
      }
    } catch (e) {
      for (const { failed } of group) failed(e);
    }
  }
}

/** The size may be a lie: what comes is counted. */
async function unpack(
  data: Uint8Array<ArrayBuffer>,
  size: number,
): Promise<Uint8Array<ArrayBuffer>> {
  const out = new Uint8Array(size);
  let at = 0;
  const packed = new Response(data).body;
  if (packed) {
    const reader = packed.pipeThrough(new DecompressionStream('deflate-raw')).getReader();
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (at + value.length > size) throw damaged();
        out.set(value, at);
        at += value.length;
      }
    } catch {
      void reader.cancel().catch(() => {});
      throw damaged();
    }
  }
  if (at !== size) throw damaged();
  return out;
}
