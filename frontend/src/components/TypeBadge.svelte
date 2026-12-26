<script lang="ts">
  import type { DocumentType } from '../lib/browse.svelte';
  import { t } from '../lib/i18n';

  // Most documents are books: only the others say what they are.
  let { type }: { type: DocumentType } = $props();
</script>

{#if type !== 'book'}<span class="type">{$t(`type_${type}`)}</span>{/if}

<style>
  .type {
    padding: 0 var(--space-2);
    border: 1px solid var(--line);
    border-radius: var(--radius-pill);
    background: var(--surface-2);
    color: var(--ink);
    font-size: var(--text-xs);
    white-space: nowrap;
  }
</style>
