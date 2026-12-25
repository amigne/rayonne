import { describe, expect, it } from 'vitest';
import { passageRange, visibleTextRange } from '../src/lib/search';

function chapter(html: string): HTMLElement {
  document.body.innerHTML = html;
  return document.body;
}

describe('passageRange', () => {
  it('counts characters without spaces, through elements', () => {
    const body = chapter('<p>One  two</p>\n<p>th<i>re</i>e four</p>');
    expect(passageRange(body, 6, 5)?.toString()).toBe('three');
    expect(passageRange(body, 3, 3)?.toString()).toBe('two');
  });

  it('skips scripts and styles', () => {
    const body = chapter('<style>p {}</style><p>one</p><script>x()</script><p>two</p>');
    expect(passageRange(body, 3, 3)?.toString()).toBe('two');
  });

  it('counts characters outside the basic plane once', () => {
    expect(passageRange(chapter('<p>😀😀end</p>'), 2, 3)?.toString()).toBe('end');
  });

  it('stops at the end of the chapter', () => {
    const body = chapter('<p>one two</p>');
    expect(passageRange(body, 3, 50)?.toString()).toBe('two');
    expect(passageRange(body, 6, 1)).toBeNull();
  });
});

describe('visibleTextRange', () => {
  it('finds a text whatever its spaces', () => {
    const body = chapter('<p>😀 A long\n   passage here</p>');
    expect(visibleTextRange(body, 'longpassage')?.toString()).toBe('long\n   passage');
  });

  it('finds nothing when the text is absent', () => {
    expect(visibleTextRange(chapter('<p>one</p>'), 'two')).toBeNull();
  });
});
