<script lang="ts">
  import { authBlob } from '../lib/api';
  import { coverVersions } from '../lib/books.svelte';
  import MadeCover from './MadeCover.svelte';

  let {
    bookId,
    path = `/books/${bookId}/cover`,
    hasCover,
    alt,
    title,
    by,
    wait = false,
    loaded,
  }: {
    bookId?: string;
    /** If it is not that of a book of a library. */
    path?: string;
    hasCover: boolean;
    alt: string;
    /** To make a cover if the book has none. */
    title?: string;
    by?: string;
    /** Goes past too fast to be worth asking for. */
    wait?: boolean;
    /** The address of the image, for a cover that is loaded elsewhere: null until then. */
    loaded?: string | null;
  } = $props();

  let url = $state('');
  // Derived, so that a cover is only loaded again if one of these changes, and not
  // each time that the list is.
  const address = $derived(path);
  const wanted = $derived(hasCover);
  const elsewhere = $derived(loaded !== undefined);
  const version = $derived(bookId ? (coverVersions.get(bookId) ?? 0) : 0);

  /** Once it is asked for, it stays. */
  let started = $state(false);
  $effect(() => {
    if (!wait) started = true;
  });

  $effect(() => {
    void version;
    if (!wanted || !started || elsewhere) return;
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

{#if loaded}
  <!-- Drawn with what is around it, and not a moment later. -->
  <img class="cover" src={loaded} {alt} decoding="sync" />
{:else if url}
  <img class="cover" src={url} {alt} loading="lazy" />
{:else if title && bookId && !hasCover}
  <MadeCover id={bookId} {title} {by} {alt} />
{:else}
  <div class="cover cover--empty"><span>{alt}</span></div>
{/if}
