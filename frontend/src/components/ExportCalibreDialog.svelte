<script lang="ts">
  import { api, ApiError, type ExportState } from '../lib/api';
  import { explain, t, locale } from '../lib/i18n';
  import { repeat } from '../lib/repeat';
  import Modal from './Modal.svelte';

  // The browser downloads by itself, so the dialog only shows how far the server is.
  let { libraryId, onClose }: { libraryId: string; onClose: () => void } = $props();

  /** After this time, the browser did not follow the link, or the server refused it. */
  const LATE_MS = 15_000;

  let ticket = $state('');
  let url = '';
  let late = $state(false);
  /** The link is no longer good, without any download. */
  let over = $state(false);
  let progress = $state<ExportState | null>(null);
  let withText = $state(false);
  /** Some of its scanned PDFs have a version with text. */
  let copies = $state(0);
  let busy = $state(false);
  let error = $state('');
  /** Why what is on screen could not be refreshed, the last time. */
  let stale = $state('');

  const running = $derived(
    ticket !== '' && !over && progress?.state !== 'done' && progress?.state !== 'failed',
  );

  const waiting = $derived(running && (!progress || progress.state === 'ready'));
  $effect(() => {
    late = false;
    if (!waiting || !tries) return;
    const timer = setTimeout(() => (late = true), LATE_MS);
    return () => clearTimeout(timer);
  });

  /** How many times the browser was asked to download. */
  let tries = $state(0);
  function download(): void {
    tries += 1;
    const link = document.createElement('a');
    link.href = url;
    // Without this, an error would replace the application.
    link.download = '';
    link.click();
  }

  async function start(): Promise<void> {
    busy = true;
    error = stale = '';
    progress = null;
    ticket = '';
    try {
      const ready = await api.exportCalibre(libraryId, withText);
      url = ready.url;
      over = false;
      download();
      ticket = ready.ticket;
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }

  $effect(() => {
    // Without an answer, the originals are exported.
    api.scans(libraryId).then(
      (scans) => (copies = scans.copies.files),
      () => {},
    );
  });

  $effect(() => {
    if (!running) return;
    const asked = ticket;
    return repeat(async () => {
      try {
        const now = await api.exportState(libraryId, asked);
        if (asked !== ticket) return;
        progress = now;
        stale = '';
      } catch (e) {
        if (asked !== ticket) return;
        stale = $explain(e);
        over = e instanceof ApiError && e.code === 'export_expired';
      }
    }, 1000);
  });

  const size = (bytes: number): string =>
    `${(bytes / 1e6).toLocaleString($locale, { maximumFractionDigits: 1 })} ${$t('megabytes')}`;
</script>

<Modal title={$t('export_calibre')} {onClose}>
  <p>{$t('export_calibre_hint')}</p>
  {#if copies}
    <label class="choice">
      <input type="checkbox" bind:checked={withText} disabled={busy || running} />
      {$t('export_with_text')} ({copies.toLocaleString($locale)})
    </label>
  {/if}

  {#if progress && progress.state !== 'ready'}
    <label class="bar">
      <span>{$t('export_books')}</span>
      <span class="muted">
        {progress.books.toLocaleString($locale)} / {progress.total.toLocaleString($locale)} · {size(
          progress.bytes,
        )}
      </span>
      <progress value={progress.total ? progress.books : 1} max={progress.total || 1}></progress>
    </label>
  {/if}
  <div role="status">
    {#if late}
      <p>{$t('export_waiting')}</p>
    {:else if running}
      <p class="muted">{$t('export_running')}</p>
    {:else if progress?.state === 'done'}
      <p>{$t('export_done')}</p>
    {/if}
  </div>
  {#if progress?.state === 'failed'}
    <p class="error" role="alert">{$t(progress.slow ? 'export_slow' : 'export_failed')}</p>
  {/if}
  {#if progress?.unknown_languages?.length}
    <p>{$t('export_unknown_languages')}{$t('colon')} {progress.unknown_languages.join(', ')}</p>
  {/if}
  {#if progress?.missing_count}
    <details>
      <summary class="error">{$t('export_missing')} ({progress.missing_count})</summary>
      <ul>
        {#each progress.missing as file, i (i)}<li>{file}</li>{/each}
        {#if progress.missing_count > progress.missing.length}<li>…</li>{/if}
      </ul>
    </details>
  {/if}
  {#if error || stale}<p class="error" role="alert">{error || stale}</p>{/if}

  <div class="actions">
    <button type="button" onclick={onClose}>{$t('close')}</button>
    {#if late}
      <button type="button" class="primary" onclick={download}>{$t('part_retry')}</button>
    {:else}
      <button type="button" class="primary" onclick={start} disabled={busy || running}>
        {$t('export_download')}
      </button>
    {/if}
  </div>
</Modal>

<style>
  .choice {
    display: flex;
    gap: var(--space-2);
    align-items: baseline;
    margin-bottom: var(--space-3);
  }
  .choice input {
    width: auto;
  }
  .bar {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: var(--space-2);
  }
  progress {
    grid-column: 1 / -1;
    width: 100%;
    accent-color: var(--accent);
  }
  ul {
    max-height: 9rem;
    overflow: auto;
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-4);
  }
</style>
