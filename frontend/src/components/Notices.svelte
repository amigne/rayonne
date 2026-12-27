<script lang="ts">
  import { notices } from '../lib/notices.svelte';
  import NoticeCard from './NoticeCard.svelte';

  /** Opens a book that a message is about. */
  let { onOpen }: { onOpen?: (bookId: string) => void } = $props();
</script>

<div class="notices">
  {#each notices.list as notice (notice.id)}<NoticeCard {notice} {onOpen} />{/each}
</div>

<style>
  /* Above the footer, and over the dialogs. */
  .notices {
    position: fixed;
    right: var(--space-4);
    bottom: calc(var(--footer-h) + var(--space-4));
    z-index: 60;
    display: flex;
    flex-direction: column;
    justify-content: flex-end;
    gap: var(--space-2);
    width: min(24rem, calc(100vw - 2 * var(--space-4)));
    max-height: calc(100vh - var(--footer-h) - 2 * var(--space-4));
    pointer-events: none;
  }
</style>
