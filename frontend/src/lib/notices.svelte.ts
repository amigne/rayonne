/** Messages at the bottom right of the window, over any page. */

import type { Upload } from './upload.svelte';

export interface Notice {
  id: number;
  text: string;
  /** Stays until it is closed. */
  error: boolean;
  /** Its progress, then its result, are shown below the text. */
  upload?: Upload;
  /** How far it is: it stays until then. */
  progress?: { done: number; all: number };
  /** Books that could not be changed: the first ones, and how many they are. */
  stayed?: { count: number; books: { id: string; title: string; why: string }[] };
  /** Takes back what was done. */
  undo?: () => Promise<void>;
  /** The book that it is about, which can be opened. */
  book?: string;
}

let list = $state.raw<Notice[]>([]);
let last = 0;
/** The last one that was cleared. */
let cleared = 0;

export const notices = {
  get list(): Notice[] {
    return list;
  },
  add(notice: Omit<Notice, 'id'>): number {
    last += 1;
    list = [...list, { ...notice, id: last }];
    return last;
  },
  /** Tells something else instead, unless it was closed. */
  change(id: number, by: Partial<Omit<Notice, 'id'>>): boolean {
    const isThere = list.some((notice) => notice.id === id);
    if (isThere) list = list.map((notice) => (notice.id === id ? { ...notice, ...by } : notice));
    return isThere;
  },
  /** Whether it was for someone who has left. */
  isCleared: (id: number): boolean => id <= cleared,
  close(id: number): void {
    list = list.filter((notice) => notice.id !== id);
  },
  /** For someone else who signs in. */
  clear(): void {
    list = [];
    cleared = last;
  },
};
