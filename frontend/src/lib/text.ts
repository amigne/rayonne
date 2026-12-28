/** The paragraphs of a description, which may be HTML: Calibre's usually are.
 * Only the text is kept, so that nothing in it can run or be loaded. */
export function paragraphs(text: string): string[] {
  if (/<\/?[a-z][^>]*>|&#?\w+;/i.test(text)) {
    const { body } = new DOMParser().parseFromString(text.replace(/\s+/g, ' '), 'text/html');
    for (const el of body.querySelectorAll('script, style')) el.remove();
    for (const el of body.querySelectorAll('li')) el.prepend('• ');
    for (const el of body.querySelectorAll(
      'br, p, div, li, ul, ol, blockquote, h1, h2, h3, h4, h5, h6',
    )) {
      el.before('\n');
      el.after('\n');
    }
    text = body.textContent ?? '';
  }
  return text
    .split(/\n+/)
    .map((line) => line.trim())
    .filter(Boolean);
}
