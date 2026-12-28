import { untrack } from 'svelte';

/** Does something now, then again some time after each end, so that slow answers do not pile up. */
export function repeat(work: () => Promise<unknown>, pause: number): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;
  async function next(): Promise<void> {
    try {
      await work();
    } finally {
      if (!stopped) timer = setTimeout(() => void next(), pause);
    }
  }
  // An effect that starts it does not start again when what the work reads changes.
  void untrack(next);
  return () => {
    stopped = true;
    clearTimeout(timer);
  };
}
