// Makes the icons that are not in SVG from `public/icon.svg`: `pnpm run icons`, once the
// browser of the tests is installed. The results are committed.
import { chromium } from '@playwright/test';
import { readFileSync, writeFileSync } from 'node:fs';

const folder = new URL('./public/', import.meta.url);
const svg = readFileSync(new URL('icon.svg', folder), 'utf-8');
const browser = await chromium.launch();

async function draw(image: string, size: number): Promise<Buffer> {
  const page = await browser.newPage({ viewport: { width: size, height: size } });
  const style = 'html, body { margin: 0; background: none } svg { display: block }';
  await page.setContent(`<style>${style}</style>${image}`);
  const png = await page.screenshot({ omitBackground: true });
  await page.close();
  return png;
}

/** An icon with several sizes, each one as a PNG image. */
function ico(images: { size: number; png: Buffer }[]): Buffer {
  const header = Buffer.alloc(6 + 16 * images.length);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(images.length, 4);
  let place = header.length;
  images.forEach(({ size, png }, i) => {
    const at = 6 + 16 * i;
    header.set([size, size], at);
    header.writeUInt16LE(1, at + 4);
    header.writeUInt16LE(32, at + 6);
    header.writeUInt32LE(png.length, at + 8);
    header.writeUInt32LE(place, at + 12);
    place += png.length;
  });
  return Buffer.concat([header, ...images.map(({ png }) => png)]);
}

const images = [];
for (const size of [16, 32, 48]) images.push({ size, png: await draw(svg, size) });
writeFileSync(new URL('favicon.ico', folder), ico(images));
// Apple rounds the corners itself, and shows what is transparent in black.
const square = svg.replace(' rx="14"', '');
writeFileSync(new URL('apple-touch-icon.png', folder), await draw(square, 180));
await browser.close();
