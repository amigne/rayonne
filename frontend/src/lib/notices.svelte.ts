/** Messages at the bottom right of the window, over any page. */

import type { Upload } from './upload.svelte';

export interface Notice {
  id: number;
  text: string;
  /** Stays until it is closed. */
  error: boolean;
  /** Its progress, then its result, are shown below the text. */
  upload?: Upload;
  /** Takes back what was done. */
  undo?: () => Promise<void>;
  /** The book that it is about, which can be opened. */
  book?: string;
}

let list = $state.raw<Notice[]>([]);
let last = 0;

export const notices = {
  get list(): Notice[] {
    return list;
  },
  add(notice: Omit<Notice, 'id'>): void {
    last += 1;
    list = [...list, { ...notice, id: last }];
  },
  close(id: number): void {
    list = list.filter((notice) => notice.id !== id);
  },
  /** For someone else who signs in. */
  clear(): void {
    list = [];
  },
};
