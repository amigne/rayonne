<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { download } from '../lib/download';
  import { explain, t } from '../lib/i18n';
  import Waiting from './Waiting.svelte';

  // Shows the pages of a comic, one or two at a time.
  let {
    bookId,
    format,
    count,
    start,
    double,
    rtl,
    onTurn,
    onShown,
  }: {
    bookId: string;
    format: string;
    count: number;
    start: number;
    double: boolean;
    rtl: boolean;
    onTurn: (first: number, last: number) => void;
    /** A page is on screen. */
    onShown: () => void;
  } = $props();

  interface Loaded {
    url: string;
    wide: boolean;
    bytes: number;
  }
  /** Above this size, few pages are kept: phones have little memory. */
  const HEAVY = 32 * 1024 * 1024;

  /** The page came, but it is not an image that the browser can show. */
  class Unshown extends Error {}

  let shown = $state<{ n: number; url: string }[]>([]);
  let error = $state('');
  let innerWidth = $state(0);
  let innerHeight = $state(0);
  // Two pages side by side would be tiny on an upright screen.
  const sideBySide = $derived(double && innerWidth > innerHeight);

  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a cache, that nothing shows
  const loaded = new Map<number, Promise<Loaded>>();
  // svelte-ignore state_referenced_locally
  let first = $state(start);
  let turn = 0;
  /** The page on screen is large, and so are the others, most often. */
  let heavy = false;
  let destroyed = false;
  const leaving = new AbortController();

  function load(n: number): Promise<Loaded> {
    let page = loaded.get(n);
    if (!page) {
      const asked = (page = fetchPage(n));
      loaded.set(n, asked);
      // A failed page can be asked for again, and may have been since.
      asked.catch(() => loaded.get(n) === asked && loaded.delete(n));
    }
    return page;
  }

  async function fetchPage(n: number): Promise<Loaded> {
    const path = `/books/${bookId}/formats/${format}/pages/${n}`;
    // A huge page can take minutes to come out of a slow storage.
    const file = await download(path, leaving.signal, undefined, true);
    const url = URL.createObjectURL(file);
    const image = new Image();
    image.src = url;
    try {
      await image.decode();
    } catch {
      URL.revokeObjectURL(url);
      throw new Unshown($t(file.size > HEAVY ? 'page_too_large' : 'page_unreadable'));
    }
    if (destroyed) URL.revokeObjectURL(url);
    return { url, wide: image.naturalWidth > image.naturalHeight, bytes: file.size };
  }

  /** Whether two pages go side by side. The cover and wide pages stay alone. */
  async function pair(left: number, right: number): Promise<boolean> {
    if (!sideBySide || left < 1 || right >= count) return false;
    const pages = await Promise.all([load(left), load(right)]).catch(() => null);
    return pages !== null && pages.every((p) => !p.wide);
  }

  /** Shows a page, with the next one if they go together and come before `end`. */
  export async function show(n: number, end = count): Promise<void> {
    const mine = ++turn;
    first = Math.max(0, Math.min(n, count - 1));
    const target = first;
    // The page stays until the next one is there. After a failure, there is none.
    if (!shown.length) error = '';
    try {
      const page = await load(target);
      const both = target + 1 < end && (await pair(target, target + 1));
      heavy = page.bytes > HEAVY;
      const second = both ? await load(target + 1) : null;
      if (mine !== turn || destroyed) return;
      shown = [{ n: target, url: page.url }];
      if (second) shown.push({ n: target + 1, url: second.url });
      error = '';
      onShown();
    } catch (e) {
      if (mine !== turn || destroyed) return;
      shown = [];
      error = e instanceof Unshown ? e.message : $explain(e);
    }
    onTurn(target, target + Math.max(0, shown.length - 1));
    keepNearby(target);
  }

  /** Loads the pages around the current one, and frees the others. */
  function keepNearby(n: number): void {
    for (const [other, page] of loaded) {
      if (heavy ? other < n - 1 || other > n + 2 : other < n - 4 || other > n + 6) {
        loaded.delete(other);
        page.then((p) => URL.revokeObjectURL(p.url)).catch(() => {});
      }
    }
    // After those on screen, only the next one.
    const next = heavy ? [n + Math.max(1, shown.length)] : [n + 1, n + 2, n + 3, n - 1, n - 2];
    for (const near of next) {
      if (near >= 0 && near < count) load(near).catch(() => {});
    }
  }

  export async function next(): Promise<void> {
    // While a page is loading, `shown` still describes the previous one.
    const step = shown[0]?.n === first ? shown.length : 1;
    if (first + step < count) await show(first + step);
  }

  export async function previous(): Promise<void> {
    if (first === 0) return;
    const mine = ++turn;
    const from = first;
    const both = await pair(from - 2, from - 1);
    if (mine === turn) await show(both ? from - 2 : from - 1, from);
  }

  // Also runs first, to show the starting page.
  $effect(() => {
    void sideBySide;
    // It reads what is shown, and changes it.
    void untrack(() => show(first));
  });

  onDestroy(() => {
    destroyed = true;
    leaving.abort();
    for (const page of loaded.values()) {
      page.then((p) => URL.revokeObjectURL(p.url)).catch(() => {});
    }
  });
</script>

<svelte:window bind:innerWidth bind:innerHeight />

{#if error}
  <p class="error" role="alert">
    {error}
    <button onclick={() => show(first)}>{$t('part_retry')}</button>
    {#if first + 1 < count}
      <button onclick={() => show(first + 1)}>{$t('page_next')}</button>
    {/if}
  </p>
{:else if !shown.length}
  <Waiting text={$t('loading')} />
{/if}
<div class={['pages', rtl && 'rtl']}>
  {#each shown as p (p.n)}
    <img src={p.url} alt={`${$t('page')} ${p.n + 1}`} />
  {/each}
</div>

<style>
  .pages {
    flex: 1;
    display: flex;
    justify-content: center;
    min-height: 0;
  }
  .rtl {
    flex-direction: row-reverse;
  }
  img {
    flex: 0 1 auto;
    min-width: 0;
    max-width: 100%;
    height: 100%;
    object-fit: contain;
  }
</style>
