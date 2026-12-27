/** Changes that would be lost by going elsewhere. */

import { getContext, setContext, untrack } from 'svelte';
import { SvelteMap, SvelteSet } from 'svelte/reactivity';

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

/** Why a dialog asks before it closes: changes, or what is shown only once. */
export type Loss = 'changes' | 'secret';

const DIALOG = Symbol();

/** What the parts of a dialog would lose if it closed. For the dialog itself. */
export function losses(): SvelteMap<symbol, Loss> {
  return setContext(DIALOG, new SvelteMap<symbol, Loss>());
}

/** Tells the dialog around a component, if any, what closing it would lose. */
export function holdDialog(loss: () => Loss | false): void {
  const held = getContext<SvelteMap<symbol, Loss> | undefined>(DIALOG);
  if (!held) return;
  const id = Symbol();
  $effect(() => {
    const now = loss();
    untrack(() => {
      if (now) held.set(id, now);
      else held.delete(id);
    });
  });
  $effect(() => () => held.delete(id));
}

/** Compares what a form holds with what it held first, or when it was last saved. */
export function draft(values: () => unknown): { readonly changed: boolean; saved: () => void } {
  const text = (): string => JSON.stringify(values());
  let kept = $state(untrack(text));
  return {
    get changed() {
      return text() !== kept;
    },
    saved: () => (kept = untrack(text)),
  };
}
