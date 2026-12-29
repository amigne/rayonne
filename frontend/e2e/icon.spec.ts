import { expect, test } from './fixtures';

test('the server gives the icons as images', async ({ page, request, baseURL }) => {
  const errors: string[] = [];
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text());
  });
  await page.goto('/');
  const icons = await page
    .locator('link[rel*=icon]')
    .evaluateAll((links) => links.map((link) => (link as HTMLLinkElement).href));
  // Browsers also ask for this one by themselves.
  expect(icons).toContain(`${baseURL}/favicon.ico`);
  for (const icon of icons) {
    const answer = await request.get(icon);
    expect(answer.status()).toBe(200);
    expect(answer.headers()['content-type'], icon).toMatch(/^image\//);
    // Drawn under the policy of the page.
    const width = await page.evaluate(async (address) => {
      const image = new Image();
      image.src = address;
      await image.decode();
      return image.naturalWidth;
    }, icon);
    expect(width).toBeGreaterThan(0);
  }
  expect(errors).toEqual([]);
});
