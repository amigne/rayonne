<script lang="ts">
  import { authBlob } from '../lib/api';
  import { coverVersions } from '../lib/books.svelte';

  let {
    bookId,
    path = `/books/${bookId}/cover`,
    hasCover,
    alt,
    wait = false,
  }: {
    bookId?: string;
    /** If it is not that of a book of a library. */
    path?: string;
    hasCover: boolean;
    alt: string;
    /** Goes past too fast to be worth asking for. */
    wait?: boolean;
  } = $props();

  let url = $state('');
  // Derived, so that a cover is only loaded again if one of these changes, and not
  // each time that the list is.
  const address = $derived(path);
  const wanted = $derived(hasCover);
  const version = $derived(bookId ? (coverVersions.get(bookId) ?? 0) : 0);

  /** Once it is asked for, it stays. */
  let started = $state(false);
  $effect(() => {
    if (!wait) started = true;
  });

  $effect(() => {
    void version;
    if (!wanted || !started) return;
    // Covers that leave the screen before they arrive are not worth waiting for.
    const request = new AbortController();
    let current = '';
    authBlob(address, request.signal)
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
