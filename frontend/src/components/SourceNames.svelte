<script lang="ts">
  import { licenses, sourceNames } from '../lib/completion';
  import { nameModules } from '../lib/modules';

  // Names the sources of a value, with a link to the page of the book in each, and to
  // the licence of those that ask for it.
  let {
    sources,
    pages,
  }: {
    sources: string[];
    /** Page of the book by source, for those that have one. */
    pages: Record<string, string | undefined>;
  } = $props();

  $effect(() => nameModules(sources));
</script>

{#each sources as source, i (source)}
  {const name = $derived($sourceNames([source]))}
  {const license = $derived($licenses[source])}
  {i ? ', ' : ''}{#if pages[source]}<a href={pages[source]} target="_blank" rel="noreferrer">
      {name} ↗
    </a>{:else}{name}{/if}
  {#if license?.url}(<a href={license.url} target="_blank" rel="noreferrer">{license.name}</a>)
  {:else if license}({license.name}){/if}
{/each}
