/** Answers that come once their dialog is closed: people can close it before, when they are late. */

import { onDestroy } from 'svelte';
import { get } from 'svelte/store';
import { t } from './i18n';
import { notices } from './notices.svelte';

/** Tells, over the page, a failure that no dialog can show any more. */
export function tellLate(title: string, error: string): void {
  notices.add({ text: `${title}${get(t)('colon')} ${error}`, error: true });
}

/** Whether the dialog that asks is still there. For the dialog itself. */
export function presence(): { readonly gone: boolean } {
  let gone = false;
  onDestroy(() => (gone = true));
  return {
    get gone() {
      return gone;
    },
  };
}
