import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { randomBytes } from 'node:crypto';

/** What a browser needs to choose a file. */
export interface Sample {
  name: string;
  mimeType: string;
  buffer: Buffer;
}

/** A ZIP archive, without compression. */
export function zip(files: [string, string | Buffer][]): Buffer {
  const parts: Buffer[] = [];
  const index: Buffer[] = [];
  let offset = 0;
  for (const [name, text] of files) {
    const content = Buffer.from(text as string);
    const fields = Buffer.alloc(26);
    fields.writeUInt16LE(20, 0);
    fields.writeUInt16LE(0x21, 8); // 1 January 1980
    fields.writeUInt32LE(crc32(content), 10);
    fields.writeUInt32LE(content.length, 14);
    fields.writeUInt32LE(content.length, 18);
    fields.writeUInt16LE(Buffer.byteLength(name), 22);
    const local = Buffer.concat([Buffer.from('PK\x03\x04'), fields, Buffer.from(name), content]);

    const place = Buffer.alloc(14);
    place.writeUInt32LE(offset, 10);
    index.push(
      Buffer.concat([Buffer.from('PK\x01\x02\x14\x00'), fields, place, Buffer.from(name)]),
    );
    parts.push(local);
    offset += local.length;
  }
  const size = index.reduce((sum, entry) => sum + entry.length, 0);
  const end = Buffer.alloc(22);
  end.write('PK\x05\x06', 'latin1');
  end.writeUInt16LE(files.length, 8);
  end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(size, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, ...index, end]);
}

/** A PNG image of one colour. */
export function png(width: number, height: number, colour: [number, number, number]): Buffer {
  const chunk = (type: string, data: Buffer): Buffer => {
    const body = Buffer.concat([Buffer.from(type), data]);
    const out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length, 0);
    body.copy(out, 4);
    out.writeUInt32BE(crc32(body), body.length + 4);
    return out;
  };
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 2], 8);
  const line = Buffer.concat([Buffer.from([0]), Buffer.alloc(width * 3, Buffer.from(colour))]);
  const pixels = Buffer.concat(Array<Buffer>(height).fill(line));
  return Buffer.concat([
    Buffer.from('\x89PNG\r\n\x1a\n', 'latin1'),
    chunk('IHDR', header),
    chunk('IDAT', deflateSync(pixels)),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

/**
 * An EPUB with short chapters: "Chapter 1", "Chapter 2"… With `ending`, the last one is
 * longer, and its table of contents leads to a heading in it. It does not use the files
 * of `unused`. Without `hasNav`, the file of its table of contents is missing. Its pages can go
 * from right to left.
 */
export function epub(
  title: string,
  author: string,
  chapters = 4,
  ending = '',
  unused: [string, Buffer][] = [],
  hasNav = true,
  isRtl = false,
): Sample {
  const numbers = Array.from({ length: chapters }, (_, i) => i + 1);
  const page = (body: string): string =>
    `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
<head><title>${title}</title></head><body>${body}</body></html>`;
  const last = `<ol><li><a href="c${chapters}.xhtml#ending">${ending}</a></li></ol>`;
  const links = numbers
    .map((n) => {
      const inner = ending && n === chapters ? last : '';
      return `<li><a href="c${n}.xhtml">Chapter ${n}</a>${inner}</li>`;
    })
    .join('');
  const more = `${'<p>Text of the chapter.</p>'.repeat(200)}<h2 id="ending">${ending}</h2>`;
  const content = `<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">${title}</dc:identifier><dc:title>${title}</dc:title>
<dc:creator>${author}</dc:creator><dc:language>en</dc:language>
<meta property="dcterms:modified">2026-01-01T00:00:00Z</meta></metadata>
<manifest><item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
${numbers.map((n) => `<item id="c${n}" href="c${n}.xhtml" media-type="application/xhtml+xml"/>`).join('')}
</manifest><spine${isRtl ? ' page-progression-direction="rtl"' : ''}>${numbers.map((n) => `<itemref idref="c${n}"/>`).join('')}</spine></package>`;
  return {
    name: `${title}.epub`,
    mimeType: 'application/epub+zip',
    buffer: zip([
      ['mimetype', 'application/epub+zip'],
      [
        'META-INF/container.xml',
        `<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="book.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>`,
      ],
      ['book.opf', content],
      ...(hasNav
        ? [['nav.xhtml', page(`<nav epub:type="toc"><ol>${links}</ol></nav>`)] as [string, string]]
        : []),
      ...numbers.map((n): [string, string] => [
        `c${n}.xhtml`,
        page(
          `<h1>Chapter ${n}</h1><p>Text of the chapter.</p>${ending && n === chapters ? more : ''}`,
        ),
      ]),
      ...unused,
    ]),
  };
}

/**
 * An EPUB of two chapters, with a note outside the reading order. The first chapter has links
 * and an image, and the image listed before that one is missing.
 */
export function linked(title: string): Sample {
  const page = (body: string): string =>
    `<html xmlns="http://www.w3.org/1999/xhtml"><head><title>${title}</title></head><body>${body}</body></html>`;
  return {
    name: `${title}.epub`,
    mimeType: 'application/epub+zip',
    buffer: zip([
      ['mimetype', 'application/epub+zip'],
      [
        'META-INF/container.xml',
        `<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="OEBPS/book.opf" media-type="application/oebps-package+xml"/>
</rootfiles></container>`,
      ],
      [
        'OEBPS/book.opf',
        `<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:identifier id="id">${title}</dc:identifier><dc:title>${title}</dc:title>
<dc:creator>George Eliot</dc:creator><dc:language>en</dc:language></metadata>
<manifest><item id="gone" href="gone.png" media-type="image/png"/>
<item id="map" href="map.png" media-type="image/png"/>
<item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/>
<item id="notes" href="notes.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/></manifest>
<spine><itemref idref="c1"/><itemref idref="notes" linear="no"/><itemref idref="c2"/></spine></package>`,
      ],
      ['OEBPS/map.png', png(200, 100, [60, 90, 160])],
      [
        'OEBPS/c1.xhtml',
        page(`<h1>Chapter 1</h1>
<p><a href="notes.xhtml#n1">The note</a> <a href="https://example.org/">The site</a></p>
<p><img src="map.png" alt="Map" usemap="#places"/><map name="places" id="places">
<area shape="rect" coords="0,0,200,100" href="c2.xhtml" alt="Chapter 2"/></map></p>`),
      ],
      ['OEBPS/notes.xhtml', page('<h1>Notes</h1><p id="n1">The text of the note.</p>')],
      ['OEBPS/c2.xhtml', page('<h1>Chapter 2</h1><p>Text of the chapter.</p>')],
    ]),
  };
}

/** An EPUB with an image of 1 MB in each chapter, that nothing can make smaller. */
export function illustrated(title: string, chapters: number): Sample {
  const page = (n: number): string =>
    `<html xmlns="http://www.w3.org/1999/xhtml"><head><title>${title}</title></head><body><h1>Chapter ${n}</h1><p><img src="${n}.png" alt="Plate ${n}"/></p></body></html>`;
  const numbers = Array.from({ length: chapters }, (_, i) => i + 1);
  const items = numbers.map(
    (n) => `<item id="c${n}" href="c${n}.xhtml" media-type="application/xhtml+xml"/>
<item id="p${n}" href="${n}.png" media-type="image/png"/>`,
  );
  const sample = epub(title, 'George Eliot');
  return {
    ...sample,
    buffer: zip([
      ['mimetype', 'application/epub+zip'],
      [
        'META-INF/container.xml',
        `<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>
<rootfile full-path="book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>`,
      ],
      [
        'book.opf',
        `<package xmlns="http://www.idpf.org/2007/opf" version="2.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">${title}</dc:identifier>
<dc:title>${title}</dc:title><dc:creator>George Eliot</dc:creator><dc:language>en</dc:language></metadata>
<manifest>${items.join('')}</manifest>
<spine>${numbers.map((n) => `<itemref idref="c${n}"/>`).join('')}</spine></package>`,
      ],
      ...numbers.flatMap((n): [string, string | Buffer][] => [
        [`c${n}.xhtml`, page(n)],
        // What follows the image is not shown.
        [`${n}.png`, Buffer.concat([png(200, 100, [20 * n, 90, 160]), randomBytes(1 << 20)])],
      ]),
    ]),
  };
}

/** A PDF with one line per page: "Sheet 1", "Sheet 2"… */
/**
 * `linked` puts a link on the first page, to the one before the last: a tall screen shows both, and
 * tells the number of the first.
 */
export function pdf(title: string, pages = 4, linked = false): Sample {
  const numbers = Array.from({ length: pages }, (_, i) => i);
  const objects = [
    '<</Type/Catalog/Pages 2 0 R>>',
    `<</Type/Pages/Kids[${numbers.map((n) => `${5 + 2 * n} 0 R`).join(' ')}]/Count ${pages}>>`,
    '<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>',
    `<</Title(${title})>>`,
    ...numbers.flatMap((n) => {
      const text = `BT /F1 24 Tf 50 700 Td (Sheet ${n + 1}) Tj ET`;
      return [
        `<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents ${6 + 2 * n} 0 R` +
          '/Resources<</Font<</F1 3 0 R>>>>' +
          (linked && n === 0
            ? `/Annots[<</Type/Annot/Subtype/Link/Rect[50 500 300 560]/Border[0 0 0]/Dest[${1 + 2 * pages} 0 R/Fit]>>]`
            : '') +
          '>>',
        `<</Length ${text.length}>>stream\n${text}\nendstream`,
      ];
    }),
  ];
  let out = '%PDF-1.4\n';
  const places = objects.map((object, i) => {
    const place = out.length;
    out += `${i + 1} 0 obj${object}endobj\n`;
    return place;
  });
  const table = places.map((place) => `${String(place).padStart(10, '0')} 00000 n \n`).join('');
  const size = objects.length + 1;
  out +=
    `xref\n0 ${size}\n0000000000 65535 f \n${table}` +
    `trailer<</Size ${size}/Root 1 0 R/Info 4 0 R>>\nstartxref\n${out.length}\n%%EOF\n`;
  return { name: `${title}.pdf`, mimeType: 'application/pdf', buffer: Buffer.from(out, 'latin1') };
}

/** A comic, with pages of different colours. */
export function comic(title: string, pages = 4, info?: string): Sample {
  return {
    name: `${title}.cbz`,
    mimeType: 'application/vnd.comicbook+zip',
    buffer: zip([
      ...Array.from({ length: pages }, (_, i): [string, Buffer] => [
        `${i + 1}.png`,
        png(200, 300, [60 * i, 90, 160]),
      ]),
      ...(info ? [['ComicInfo.xml', Buffer.from(info)] as [string, Buffer]] : []),
    ]),
  };
}

/** A PDF whose only page is an image of this text: `backend/testdata/scan-french.png`. */
export function scan(title: string): Sample {
  const png = readFileSync(resolve(import.meta.dirname, '../../backend/testdata/scan-french.png'));
  const image: Buffer[] = [];
  for (let at = 8; at < png.length; at += 12 + png.readUInt32BE(at)) {
    const content = png.subarray(at + 8, at + 8 + png.readUInt32BE(at));
    if (png.toString('latin1', at + 4, at + 8) === 'IDAT') image.push(content);
  }
  const data = Buffer.concat(image);
  const [width, height] = [png.readUInt32BE(16), png.readUInt32BE(20)];
  const draw = 'q 595 0 0 842 0 0 cm /I Do Q';
  // A PDF compresses images in the same way.
  const start = `%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>>>>>endobj
4 0 obj<</Length ${draw.length}>>stream
${draw}
endstream endobj
6 0 obj<</Title(${title})>>endobj
5 0 obj<</Type/XObject/Subtype/Image/Width ${width}/Height ${height}/ColorSpace/DeviceGray/BitsPerComponent 2/Filter/FlateDecode/DecodeParms<</Predictor 15/Columns ${width}/BitsPerComponent 2>>/Length ${data.length}>>stream
`;
  const end = '\nendstream endobj\ntrailer<</Root 1 0 R/Info 6 0 R>>\n%%EOF\n';
  const buffer = Buffer.concat([Buffer.from(start), data, Buffer.from(end)]);
  return { name: `${title}.pdf`, mimeType: 'application/pdf', buffer };
}
