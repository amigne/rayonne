/** Changes that would be lost by going elsewhere. */

import { untrack } from 'svelte';
import { SvelteSet } from 'svelte/reactivity';

const drafts = new SvelteSet<symbol>();
let waiting = $state.raw<(() => void) | null>(null);

export const unsaved = {
  get any(): boolean {
    return drafts.size > 0;
  },
  /** Someone wants to go elsewhere, and has to confirm it. */
  get asking(): boolean {
    return waiting !== null;
  },
  /** Goes elsewhere, at once if nothing would be lost. */
  leave(go: () => void): void {
    if (drafts.size) waiting = go;
    else go();
  },
  stay(): void {
    waiting = null;
  },
  discard(): void {
    const go = waiting;
    waiting = null;
    drafts.clear();
    go?.();
  },
};

/**
 * Follows what a form holds, for as long as its component is there. Call `saved` each
 * time that it is the same as on the server.
 */
export function follow(values: () => unknown): { saved: () => void } {
  const id = Symbol();
  let kept = $state<string | null>(null);
  const text = (): string => JSON.stringify(values());
  $effect(() => {
    const changed = kept !== null && text() !== kept;
    untrack(() => {
      if (changed) drafts.add(id);
      else drafts.delete(id);
    });
  });
  $effect(() => () => drafts.delete(id));
  return { saved: () => (kept = untrack(text)) };
}
