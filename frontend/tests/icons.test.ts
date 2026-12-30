import { existsSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { expect, it } from 'vitest';

const root = resolve(import.meta.dirname, '..');
const page = new DOMParser().parseFromString(
  readFileSync(resolve(root, 'index.html'), 'utf-8'),
  'text/html',
);
const file = (address: string) => resolve(root, 'public', address.slice(1));

it('the icons that the page names are images', () => {
  const links = [...page.querySelectorAll<HTMLLinkElement>('link[rel*=icon]')];
  const named = links.map((link) => link.getAttribute('href')!);
  expect(named).toEqual(['/favicon.ico', '/icon.svg', '/apple-touch-icon.png']);
  for (const address of named) expect(existsSync(file(address)), address).toBe(true);

  // Three sizes in one file, each one in PNG.
  const icon = readFileSync(file('/favicon.ico'));
  expect([icon.readUInt16LE(0), icon.readUInt16LE(2), icon.readUInt16LE(4)]).toEqual([0, 1, 3]);
  const sizes = [0, 1, 2].map((i) => {
    const place = icon.readUInt32LE(6 + 16 * i + 12);
    expect(icon.toString('latin1', place + 1, place + 4)).toBe('PNG');
    return icon.readUInt32BE(place + 16);
  });
  expect(sizes).toEqual([16, 32, 48]);

  const apple = readFileSync(file('/apple-touch-icon.png'));
  expect(apple.toString('latin1', 1, 4)).toBe('PNG');
  expect([apple.readUInt32BE(16), apple.readUInt32BE(20)]).toEqual([180, 180]);

  const drawing = readFileSync(file('/icon.svg'), 'utf-8');
  const svg = new DOMParser().parseFromString(drawing, 'image/svg+xml').documentElement;
  expect(svg.localName).toBe('svg');
  // A letter as text would depend on the fonts of the device.
  expect(svg.querySelector('text')).toBeNull();
});
