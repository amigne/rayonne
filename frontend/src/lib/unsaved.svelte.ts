/** What would be lost by going elsewhere, or by closing the page. */

import { getContext, setContext, untrack } from 'svelte';
import { SvelteMap } from 'svelte/reactivity';

/** Why something asks before it closes: changes, or what is shown only once. */
export type Loss = 'changes' | 'secret';

const drafts = new SvelteMap<symbol, Loss>();
/** What stays when going elsewhere, but not when the page itself is closed. */
const pending = new SvelteMap<symbol, Loss>();
let waiting = $state.raw<(() => void) | null>(null);

/** Changes matter more than what is shown once. */
const worst = (held: SvelteMap<symbol, Loss>): Loss | false =>
  [...held.values()].includes('changes') ? 'changes' : held.size > 0 && 'secret';

export const unsaved = {
  get any(): boolean {
    return drafts.size > 0;
  },
  get loss(): Loss | false {
    return worst(drafts);
  },
  /** Closing the page would lose something. */
  get onPage(): boolean {
    return drafts.size > 0 || pending.size > 0;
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

/** Keeps what a component would lose in `held`, for as long as it is there. */
function hold(held: SvelteMap<symbol, Loss>, loss: () => Loss | false): void {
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

/** Going elsewhere in the application asks first, and so does closing the page. */
export const holdView = (loss: () => Loss | false): void => hold(drafts, loss);

/** Only closing the page asks first. */
export const holdPage = (loss: () => Loss | false): void => hold(pending, loss);

/** Closing the page would stop this work: it asks first. */
export async function holdDuring<T>(work: Promise<T>): Promise<T> {
  const id = Symbol();
  pending.set(id, 'changes');
  try {
    return await work;
  } finally {
    pending.delete(id);
  }
}

/**
 * Follows what a form holds, for as long as its component is there. Call `saved` each
 * time that it is the same as on the server.
 */
export function follow(values: () => unknown): { saved: () => void } {
  let kept = $state<string | null>(null);
  const text = (): string => JSON.stringify(values());
  holdView(() => kept !== null && text() !== kept && 'changes');
  return { saved: () => (kept = untrack(text)) };
}

const DIALOG = Symbol();

/** What the parts of a dialog would lose if it closed. For the dialog itself. */
export function losses(): SvelteMap<symbol, Loss> {
  return setContext(DIALOG, new SvelteMap<symbol, Loss>());
}

/** Tells the dialog around a component, if any, what closing it would lose. */
export function holdDialog(loss: () => Loss | false): void {
  const held = getContext<SvelteMap<symbol, Loss> | undefined>(DIALOG);
  if (held) hold(held, loss);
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
