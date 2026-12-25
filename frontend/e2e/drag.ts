import type { Locator, Page } from '@playwright/test';
import type { Sample } from './books';

/** Drags files over an element, and drops them unless `end` is false. */
export async function drop(
  page: Page,
  target: Locator,
  books: Sample[],
  end = true,
): Promise<void> {
  const files = books.map(({ name, mimeType, buffer }) => ({
    name,
    type: mimeType,
    content: buffer.toString('base64'),
  }));
  const dataTransfer = await page.evaluateHandle((files) => {
    const data = new DataTransfer();
    for (const { name, type, content } of files) {
      const bytes = Uint8Array.from(atob(content), (c) => c.charCodeAt(0));
      data.items.add(new File([bytes], name, { type }));
    }
    return data;
  }, files);
  await target.dispatchEvent('dragover', { dataTransfer });
  if (end) await target.dispatchEvent('drop', { dataTransfer });
}
