/** Images that people choose as a cover, before they are sent. */

const LONGEST = 1600;

/** Converts any image that the browser can read to a JPEG of a reasonable size. */
export async function toCover(file: Blob): Promise<Blob> {
  const image = await createImageBitmap(file);
  const scale = Math.min(1, LONGEST / Math.max(image.width, image.height));
  const canvas = document.createElement('canvas');
  canvas.width = Math.max(1, Math.round(image.width * scale));
  canvas.height = Math.max(1, Math.round(image.height * scale));
  const context = canvas.getContext('2d')!;
  // JPEG has no transparency, which would otherwise turn black.
  context.fillStyle = '#fff';
  context.fillRect(0, 0, canvas.width, canvas.height);
  context.drawImage(image, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, 'image/jpeg', 0.9));
  if (!blob) throw new Error('unreadable image');
  return blob;
}

/** A JPEG that came as text. */
export function fromBase64(text: string): Blob {
  const bytes = Uint8Array.from(atob(text), (letter) => letter.charCodeAt(0));
  return new Blob([bytes], { type: 'image/jpeg' });
}

/** Whether two images are the same file. */
export async function areSame(one: Blob, other: Blob): Promise<boolean> {
  if (one.size !== other.size) return false;
  const [a, b] = (await Promise.all([one.arrayBuffer(), other.arrayBuffer()])).map(
    (buffer) => new Uint8Array(buffer),
  );
  return a.every((byte, i) => byte === b[i]);
}

/** Below this size, in pixels, a cover is blurred on the page of a book. */
export const isSmall = (width: number, height: number): boolean =>
  Math.min(width, height) < 300 || Math.max(width, height) < 400;
