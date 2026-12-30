const TICK_MS = 250;

/** What was waited for did not come in time. */
export class Late extends Error {}

/**
 * Waits for `work`, which may never end, for a limited time on screen: browsers slow
 * down what is in a tab that is not shown, or stop it.
 */
export async function inTime<T>(work: Promise<T>, ms: number): Promise<T> {
  let left = ms;
  let timer: ReturnType<typeof setInterval> | undefined;
  const late = new Promise<never>((_, reject) => {
    timer = setInterval(() => {
      if (document.visibilityState === 'visible') left -= TICK_MS;
      if (left <= 0) reject(new Late('it took too long'));
    }, TICK_MS);
  });
  try {
    return await Promise.race([work, late]);
  } finally {
    clearInterval(timer);
  }
}
