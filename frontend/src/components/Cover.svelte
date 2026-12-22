<script lang="ts">
  import { authBlob } from '../lib/api';

  let { bookId, hasCover, alt }: { bookId: string; hasCover: boolean; alt: string } = $props();

  let url = $state('');

  $effect(() => {
    if (!hasCover) return;
    let revoked = false;
    let current = '';
    authBlob(`/books/${bookId}/cover`)
      .then((b) => {
        if (revoked) return;
        current = URL.createObjectURL(b);
        url = current;
      })
      .catch(() => {
        /* pas de couverture */
      });
    return () => {
      revoked = true;
      if (current) URL.revokeObjectURL(current);
    };
  });
</script>

{#if url}
  <img class="cover" src={url} {alt} loading="lazy" />
{:else}
  <div class="cover cover--empty"><span>{alt}</span></div>
{/if}
