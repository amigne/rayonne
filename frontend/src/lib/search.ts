import type { Article } from './api';
import type { DocumentType } from './browse.svelte';
import type { Issue } from './issues';

/** A place where the reader can open a document. */
export interface Destination {
  /**
   * `page` of a PDF or a comic from 1, or chapter of an EPUB with a place in its text or
   * the name of one.
   */
  location: { page?: number; spine?: number; href?: string; offset?: number; anchor?: string };
  /** Number of characters of a passage, without spaces. */
  length?: number;
  text?: { text: string; found: boolean }[];
}

/** A passage found by the search, and where it is. */
export interface Passage extends Destination {
  format: string;
  length: number;
  text: { text: string; found: boolean }[];
  cut_start: boolean;
  cut_end: boolean;
}

export interface SearchResult {
  id: string;
  library_id: string;
  type: DocumentType;
  title: string;
  issue: Issue | null;
  authors: string[];
  has_cover: boolean;
  /** Those that match, in a newspaper or a magazine. `format` has their pages. */
  articles: (Article & { format: string | null })[];
  passages: Passage[];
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

/** Finds a text, given without spaces, in what an element shows. */
export function visibleTextRange(element: Element, text: string): Range | null {
  const all = (element.textContent ?? '').replace(/\s/g, '');
  const at = all.indexOf(text);
  if (at < 0) return null;
  // Characters, which `slice` and `length` do not count.
  const count = (part: string) => Array.from(part).length;
  return passageRange(element, count(all.slice(0, at)), count(text));
}
