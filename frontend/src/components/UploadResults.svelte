<script lang="ts">
  import { explain, sending, t } from '../lib/i18n';
  import type { Item } from '../lib/upload.svelte';
  import Filling from './Filling.svelte';

  let { items }: { items: Item[] } = $props();
</script>

<ul>
  {#each items as item, i (i)}
    <li class={item.state}>
      {#if item.state === 'uploading'}<Filling name={item.name} sent={item.sent} />{/if}
      <span class="name">{item.name}</span>
      <span class="status">
        {#if item.state === 'waiting'}{$t('upload_waiting')}
        {:else if item.state === 'uploading'}{$sending(item.sent)}
        {:else if item.state === 'imported'}{$t('upload_ok')} · {item.title ?? item.name}
        {:else if item.state === 'restored'}{$t('upload_restored')} · {item.title ?? item.name}
        {:else if item.state === 'duplicate'}{$t('upload_duplicate')}
        {:else}{$t('upload_error')} · {$explain(item.error)}
        {/if}
      </span>
    </li>
  {/each}
</ul>

<style>
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    max-height: 14rem;
    overflow: auto;
  }
  li {
    position: relative;
    isolation: isolate;
    overflow: hidden;
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 0 var(--space-3);
    padding: var(--space-1) var(--space-2);
    border-radius: var(--radius-sm);
    background: var(--surface-2);
    font-size: var(--text-sm);
  }
  .name {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .status {
    overflow-wrap: anywhere;
    color: var(--muted);
  }
  /* Readable over the part that is filled. */
  .uploading .status {
    color: var(--ink);
  }
  .imported .status {
    color: var(--success);
  }
  .duplicate .status {
    color: var(--warning);
  }
  .error .status {
    color: var(--danger);
  }
</style>
