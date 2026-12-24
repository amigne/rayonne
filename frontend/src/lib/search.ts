/** What was on screen in the library, to find it again after reading a book. */
export const lastSearch = { library: '', query: '' };

/** Where a passage is, as given by the search. */
export interface Passage {
  format: string;
  /** `page` of a PDF from 1, or chapter of an EPUB and place in its text. */
  location: { page?: number; spine?: number; href?: string; offset?: number };
  /** Number of characters, without spaces. */
  length: number;
}

export interface Excerpt extends Passage {
  text: { text: string; found: boolean }[];
  cut_start: boolean;
  cut_end: boolean;
}

export interface SearchResult {
  id: string;
  title: string;
  authors: string[];
  has_cover: boolean;
  passages: Excerpt[];
}

/**
 * Finds a passage in a chapter. The server counts characters without spaces, as
 * browsers and its own text extraction do not agree on these.
 */
export function passageRange(body: Element, offset: number, length: number): Range | null {
  const doc = body.ownerDocument;
  const walker = doc.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  const range = doc.createRange();
  let seen = 0;
  let started = false;
  let last: Node | null = null;
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    if (/^(script|style)$/i.test(node.parentElement?.localName ?? '')) continue;
    let at = 0;
    for (const char of node.data) {
      if (!/\s/.test(char)) {
        if (!started && seen >= offset) {
          range.setStart(node, at);
          started = true;
        }
        seen += 1;
        if (started && seen >= offset + length) {
          range.setEnd(node, at + char.length);
          return range;
        }
      }
      at += char.length;
    }
    last = node;
  }
  if (!started || !last) return null;
  range.setEnd(last, (last as Text).length);
  return range;
}
