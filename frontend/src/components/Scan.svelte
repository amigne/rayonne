<script lang="ts">
  import { untrack } from 'svelte';
  import { api, authBlob, saveBlob, type BookRecord } from '../lib/api';
  import { explain, fileSize, fill, t } from '../lib/i18n';
  import { languageName } from '../lib/languages';
  import { scanTexts, type Scan } from '../lib/scans';

  // Tells that pages of the book are only images, and how their reading goes.
  let { book, scan: first }: { book: BookRecord; scan: Scan } = $props();

  let now = $state.raw<Scan>(untrack(() => first));
  let busy = $state(false);
  let error = $state('');

  async function load(): Promise<void> {
    try {
      now = (await api.book(book.id)).scan ?? now;
    } catch {
      // The next time, maybe.
    }
  }
  $effect(() => {
    const isWaiting =
      now.state === 'waiting' ||
      (now.state === 'done' && now.again > 0) ||
      now.copy?.state === 'waiting';
    if (!isWaiting) return;
    const timer = setInterval(() => void load(), 5000);
    return () => clearInterval(timer);
  });

  async function start(second = false): Promise<void> {
    busy = true;
    error = '';
    try {
      await api.startScans(book.library_id, [], [book.id], { again: now.state === 'done', second });
      await load();
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }

  async function copy(): Promise<void> {
    const { id, title } = book;
    busy = true;
    error = '';
    try {
      if (now.copy?.state === 'ready') {
        const file = await authBlob(`/books/${id}/formats/PDF/text`);
        saveBlob(file, `${title} (${$t('scan_copy_name')}).pdf`);
      } else {
        now = { ...now, copy: await api.askScanCopy(id) };
      }
    } catch (e) {
      error = $explain(e);
      await load();
    }
    busy = false;
  }
</script>

<div class="scan">
  {#each scanTexts(now) as text (text)}
    <p class="muted">
      {$fill($t(text), {
        done: now.read,
        all: now.pages,
        count: { scan_failed: now.failed, scan_poor: now.poor }[text] ?? now.again,
        language: now.missing ? $languageName(now.missing) : '',
      })}
    </p>
  {/each}
  {#if book.can_download && now.copy}
    <div class="copy">
      {#if now.copy.state === 'waiting'}
        <p class="muted" role="status">{$t('scan_copy_waiting')}</p>
      {:else if now.copy.state === 'refused'}
        <p class="muted">{$t(`scan_copy_${now.copy.reason ?? 'failed'}`)}</p>
      {:else}
        <button class="link" disabled={busy} onclick={copy}>
          {$t(now.copy.state === 'ready' ? 'scan_copy_download' : 'scan_copy')}
        </button>
        {#if now.copy.state === 'ready'}<span class="muted">{$fileSize(now.copy.size)}</span>{/if}
        <p class="muted">{$t('scan_copy_about')}</p>
      {/if}
    </div>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if book.can_manage && ['done', 'left', 'language'].includes(now.state)}
    <button class="link" disabled={busy} onclick={() => start()}>
      {$t(now.state === 'done' ? 'scan_again' : 'scan_start')}
    </button>
    {#if now.state === 'done' && now.can_again && !now.again}
      <button
        class="link"
        disabled={busy}
        title={$t('scan_second_about')}
        onclick={() => start(true)}
      >
        {$t('scan_second')}
      </button>
    {/if}
  {/if}
</div>

<style>
  .copy {
    margin: var(--space-3) 0;
  }
  .scan p {
    margin: var(--space-2) 0;
    font-size: var(--text-sm);
  }
  .link {
    margin-right: var(--space-4);
    padding: 0;
    border: none;
    background: none;
    color: var(--accent);
  }
</style>
