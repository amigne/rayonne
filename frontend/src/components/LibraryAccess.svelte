<script lang="ts">
  import { api, type User } from '../lib/api';
  import type { Library } from '../lib/browse.svelte';
  import { explain, t } from '../lib/i18n';
  import LibraryMembers from './LibraryMembers.svelte';

  // Who has access to the libraries that this person administers.
  let { user }: { user: User } = $props();

  let libraries = $state<Library[] | null>(null);
  let selected = $state('');
  let emails = $state<string[]>([]);
  let error = $state('');

  async function load(): Promise<void> {
    error = '';
    try {
      const all = (await api.libraries()).libraries;
      libraries = all.filter((library) => library.role === 'admin');
      if (!libraries.some(({ id }) => id === selected)) selected = libraries[0]?.id ?? '';
      if (user.is_global_admin) emails = (await api.adminUsers()).users.map((u) => u.email);
    } catch (e) {
      error = $explain(e);
    }
  }
  $effect(() => void load());
</script>

<h3>{$t('admin_access')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if libraries?.length}
  <select bind:value={selected} aria-label={$t('libraries')}>
    {#each libraries as library (library.id)}
      <option value={library.id}>{library.name}</option>
    {/each}
  </select>
  <LibraryMembers libraryId={selected} suggestions={emails} onChanged={load} />
{:else if libraries}
  <p class="muted">{$t('no_admin_libraries')}</p>
{:else if !error}
  <p class="muted">{$t('loading')}</p>
{/if}

<style>
  select {
    max-width: 26rem;
  }
</style>
