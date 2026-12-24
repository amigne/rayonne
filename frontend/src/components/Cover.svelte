<script lang="ts">
  import { authBlob } from '../lib/api';

  let { bookId, hasCover, alt }: { bookId: string; hasCover: boolean; alt: string } = $props();

  let url = $state('');

  $effect(() => {
    if (!hasCover) return;
    // Covers that leave the screen before they arrive are not worth waiting for.
    const request = new AbortController();
    let current = '';
    authBlob(`/books/${bookId}/cover`, request.signal)
      .then((blob) => {
        if (!request.signal.aborted) url = current = URL.createObjectURL(blob);
      })
      .catch(() => {
        /* no cover */
      });
    return () => {
      request.abort();
      if (current) URL.revokeObjectURL(current);
      url = '';
    };
  });
</script>

{#if url}
  <img class="cover" src={url} {alt} loading="lazy" />
{:else}
  <div class="cover cover--empty"><span>{alt}</span></div>
{/if}
