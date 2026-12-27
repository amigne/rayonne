<script lang="ts">
  import { api, type SimilarBook } from '../lib/api';
  import { cardTitle, issueLine, shownTitle, t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import TypeBadge from './TypeBadge.svelte';

  let { bookId, onOpen }: { bookId: string; onOpen: (id: string) => void } = $props();

  let items = $state<SimilarBook[]>([]);

  $effect(() => {
    api
      .similar(bookId)
      .then((r) => (items = r.results ?? []))
      .catch(() => (items = []));
  });
</script>

{#if items.length}
  <div class="similar">
    <h3>{$t('similar')}</h3>
    <div class="books books--carousel">
      {#each items as b (b.id)}
        <button class="card" onclick={() => onOpen(b.id)}>
          <Cover
            bookId={b.id}
            hasCover={b.has_cover}
            alt={$shownTitle(b)}
            title={$cardTitle(b)}
            by={$issueLine(b)}
          />
          <div class="card__meta">
            <span class="card__title">{$cardTitle(b)}</span>
            <span class="card__authors">{$issueLine(b)}</span>
          </div>
          <span class="badges"><TypeBadge type={b.type} /></span>
        </button>
      {/each}
    </div>
  </div>
{/if}
