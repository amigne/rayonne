<script lang="ts">
  import { authBlob } from '../lib/api';

  let {
    bookId,
    path = `/books/${bookId}/cover`,
    hasCover,
    alt,
  }: {
    bookId?: string;
    /** If it is not that of a book of a library. */
    path?: string;
    hasCover: boolean;
    alt: string;
  } = $props();

  let url = $state('');

  $effect(() => {
    if (!hasCover) return;
    // Covers that leave the screen before they arrive are not worth waiting for.
    const request = new AbortController();
    let current = '';
    authBlob(path, request.signal)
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
