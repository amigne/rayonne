/** Following what the server does to many books after its answer. */

import { ApiError } from './api';

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
/** Answers that may be missing in a row before giving up. */
const PATIENCE = 5;

/** Asks how far it is until it is over. Fails if the server no longer tells. */
export async function follow<T extends { over: boolean }>(
  ask: () => Promise<T>,
  onProgress: (state: T) => void,
): Promise<T> {
  let missing = 0;
  for (let first = true; ; first = false) {
    await wait(first ? 200 : 700);
    try {
      const state = await ask();
      missing = 0;
      onProgress(state);
      if (state.over) return state;
    } catch (e) {
      missing += 1;
      if (missing >= PATIENCE || (e instanceof ApiError && e.status < 500)) throw e;
    }
  }
}
