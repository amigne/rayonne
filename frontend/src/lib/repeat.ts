import { untrack } from 'svelte';
import { inTime } from './wait';

/** An answer that takes longer is not waited for: it may never come. */
const LONGEST_MS = 30_000;

/** Does something now, then again some time after each end, so that slow answers do not pile up. */
export function repeat(work: () => Promise<unknown>, pause: number): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let stopped = false;
  async function next(): Promise<void> {
    // The work tells itself what fails.
    await inTime(work(), LONGEST_MS).catch(() => {});
    if (!stopped) timer = setTimeout(() => void next(), pause);
  }
  // An effect that starts it does not start again when what the work reads changes.
  void untrack(next);
  return () => {
    stopped = true;
    clearTimeout(timer);
  };
}
