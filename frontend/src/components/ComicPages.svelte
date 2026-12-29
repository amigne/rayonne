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
  }

  let shown = $state<{ n: number; url: string }[]>([]);
  let error = $state('');
  let innerWidth = $state(0);
  let innerHeight = $state(0);
  // Two pages side by side would be tiny on an upright screen.
  const sideBySide = $derived(double && innerWidth > innerHeight);

  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- a cache, that nothing shows
  const loaded = new Map<number, Promise<Loaded>>();
  // svelte-ignore state_referenced_locally
  let first = start;
  let turn = 0;
  let destroyed = false;
  const leaving = new AbortController();

  function load(n: number): Promise<Loaded> {
    let page = loaded.get(n);
    if (!page) {
      page = fetchPage(n);
      loaded.set(n, page);
      // A failed page can be asked for again.
      page.catch(() => loaded.delete(n));
    }
    return page;
  }

  async function fetchPage(n: number): Promise<Loaded> {
    const url = URL.createObjectURL(
      await download(`/books/${bookId}/formats/${format}/pages/${n}`, leaving.signal),
    );
    const image = new Image();
    image.src = url;
    try {
      await image.decode();
    } catch {
      URL.revokeObjectURL(url);
      throw new Error($t('page_unreadable'));
    }
    if (destroyed) URL.revokeObjectURL(url);
    return { url, wide: image.naturalWidth > image.naturalHeight };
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
      const second = both ? await load(target + 1) : null;
      if (mine !== turn || destroyed) return;
      shown = [{ n: target, url: page.url }];
      if (second) shown.push({ n: target + 1, url: second.url });
      error = '';
      onShown();
    } catch (e) {
      if (mine !== turn || destroyed) return;
      shown = [];
      error = e instanceof Error ? $explain(e) : $t('page_unreadable');
    }
    onTurn(target, target + Math.max(0, shown.length - 1));
    keepNearby(target);
  }

  /** Loads the pages around the current one, and frees the others. */
  function keepNearby(n: number): void {
    for (const [other, page] of loaded) {
      if (other < n - 4 || other > n + 6) {
        loaded.delete(other);
        page.then((p) => URL.revokeObjectURL(p.url)).catch(() => {});
      }
    }
    for (const near of [n + 1, n + 2, n + 3, n - 1, n - 2]) {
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
