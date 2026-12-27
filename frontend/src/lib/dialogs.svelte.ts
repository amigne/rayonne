/** The dialogs that are open: only the last one answers to the keyboard. */

import { SvelteSet } from 'svelte/reactivity';

const open = new SvelteSet<symbol>();

export const dialogs = {
  get any(): boolean {
    return open.size > 0;
  },
  isLast: (id: symbol): boolean => [...open].at(-1) === id,
  add: (id: symbol): unknown => open.add(id),
  remove: (id: symbol): unknown => open.delete(id),
};
