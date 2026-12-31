<script lang="ts">
  import { dialogs } from '../lib/dialogs.svelte';
  import { fill, t } from '../lib/i18n';
  import { notices, type Notice } from '../lib/notices.svelte';
  import UploadResults from './UploadResults.svelte';

  let { notice, onOpen }: { notice: Notice; onOpen?: (bookId: string) => void } = $props();

  const upload = $derived(notice.upload);
  const stays = $derived(notice.error || notice.progress || upload?.busy || upload?.failed);
  const progress = $derived.by(() => {
    if (notice.progress) return $fill($t('move_progress'), notice.progress);
    if (!upload) return '';
    const { busy, done, failed, items } = upload;
    const key = busy ? 'upload_progress' : failed ? 'upload_failures' : 'upload_finished';
    return $fill($t(key), { done, failed, all: items.length });
  });

  // Long enough to read it, and not while someone does.
  let reading = $state(false);
  $effect(() => {
    if (stays || reading) return;
    const time = 8000 + 1000 * (upload?.items.length ?? 0);
    const timer = setTimeout(() => notices.close(notice.id), time);
    return () => clearTimeout(timer);
  });
</script>

<div
  class={['notice', notice.error && 'error']}
  role="group"
  aria-label={notice.text}
  onpointerenter={() => (reading = true)}
  onpointerleave={() => (reading = false)}
  onfocusin={() => (reading = true)}
  onfocusout={() => (reading = false)}
>
  <div class="head">
    <div role={notice.error ? 'alert' : 'status'}>
      <p class="text">{notice.text}</p>
      {#if progress}<p class="progress">{progress}</p>{/if}
    </div>
    <button
      class="ghost"
      aria-label={$t('close')}
      title={$t('close')}
      onclick={() => notices.close(notice.id)}
    >
      ✕
    </button>
  </div>
  {#if notice.undo || (notice.book && onOpen)}
    <div class="actions">
      {#if notice.undo}
        <button
          onclick={() => {
            notices.close(notice.id);
            void notice.undo?.();
          }}
        >
          {$t('undo')}
        </button>
      {/if}
      {#if notice.book && onOpen}
        {const id = $derived(notice.book)}
        <button
          disabled={dialogs.any}
          onclick={() => {
            notices.close(notice.id);
            onOpen(id);
          }}
        >
          {$t('open_book')}
        </button>
      {/if}
    </div>
  {/if}
  {#if notice.stayed?.count}
    {const { count, books } = $derived(notice.stayed)}
    <p>{$t('move_stayed')}{$t('colon')} {count}</p>
    <ul>
      {#each books as { id, title, why } (id)}<li><strong>{title}</strong> — {why}</li>{/each}
      {#if count > books.length}
        <li>{$fill($t('move_more'), { count: count - books.length })}</li>
      {/if}
    </ul>
  {/if}
  {#if upload}<UploadResults items={upload.items} />{/if}
</div>

<style>
  .notice {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-left: 4px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow-lg);
    pointer-events: auto;
  }
  .notice.error {
    border-left-color: var(--danger);
  }
  .head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: var(--space-2);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  ul {
    max-height: 30vh;
    margin: 0;
    padding-left: var(--space-4);
    overflow-y: auto;
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .progress {
    color: var(--muted);
    font-size: var(--text-sm);
  }
</style>
