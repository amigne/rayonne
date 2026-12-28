<script lang="ts">
  import { browse, type Catalogue, type Library } from '../lib/browse.svelte';
  import { t } from '../lib/i18n';
  import CatalogueDialog from './CatalogueDialog.svelte';

  // Chooses one library, all of them, some of them, or a saved catalogue.
  let {
    libraries,
    catalogues,
    onChoose,
    onSaved,
  }: {
    libraries: Library[];
    catalogues: Catalogue[];
    /** `catalogue` is '' for libraries that are not one. */
    onChoose: (libraries: string[], catalogue: string) => void;
    /** Catalogues were saved or deleted; the one given is to be shown. */
    onSaved: (catalogue: string) => void;
  } = $props();

  let dialog = $state<'' | 'new' | 'edit'>('');

  const saved = $derived(catalogues.find((c) => c.id === browse.catalogue));
  const value = $derived.by(() => {
    if (browse.catalogue) return browse.catalogue;
    return browse.libraries.length === 1 ? browse.libraries[0] : 'some';
  });

  function choose(e: Event & { currentTarget: HTMLSelectElement }): void {
    const chosen = e.currentTarget.value;
    // Shows the choice once it is made: opening the dialog is not one.
    e.currentTarget.value = value;
    if (chosen === 'combine') {
      dialog = 'new';
    } else if (chosen === 'all') {
      onChoose(
        libraries.map((l) => l.id),
        'all',
      );
    } else {
      const catalogue = catalogues.find((c) => c.id === chosen);
      if (catalogue) onChoose(catalogue.libraries, chosen);
      else if (chosen !== 'some') onChoose([chosen], '');
    }
  }
</script>

<select {value} onchange={choose} aria-label={$t('libraries')}>
  {#each libraries as library (library.id)}
    <option value={library.id}>{library.name}</option>
  {/each}
  {#if catalogues.length}
    <optgroup label={$t('catalogues')}>
      {#each catalogues as catalogue (catalogue.id)}
        <option value={catalogue.id}>{catalogue.name}</option>
      {/each}
    </optgroup>
  {/if}
  {#if libraries.length > 1 || browse.catalogue === 'all'}
    <option value="all">{$t('all_libraries')}</option>
  {/if}
  {#if value === 'some' && libraries.length}
    <option value="some">{browse.libraries.length} {$t('some_libraries')}</option>
  {/if}
  {#if libraries.length > 1}
    <option value="combine">{$t('combine_libraries')}</option>
  {/if}
</select>
{#if saved}
  <button
    onclick={() => (dialog = 'edit')}
    title={$t('edit_catalogue')}
    aria-label={$t('edit_catalogue')}
  >
    ✎
  </button>
{/if}

{#if dialog}
  <CatalogueDialog
    {libraries}
    catalogue={dialog === 'edit' ? saved : undefined}
    onClose={() => (dialog = '')}
    onShow={(chosen) => {
      dialog = '';
      onChoose(chosen, '');
    }}
    onSaved={(id) => {
      dialog = '';
      onSaved(id);
    }}
  />
{/if}

<style>
  select {
    max-width: 16rem;
  }
</style>
