<script lang="ts">
  import { api } from '../lib/api';
  import { t } from '../lib/i18n';
  import Cover from './Cover.svelte';

  let { onOpen }: { onOpen: (bookId: string) => void } = $props();

  type ViewMode = 'list' | 'grid' | 'shelves' | 'carousel';

  let libraries = $state<any[]>([]);
  let currentLib = $state('');
  let books = $state<any[]>([]);
  let total = $state(0);
  let q = $state('');
  let sort = $state('title');
  let mode = $state<ViewMode>('grid');
  let loading = $state(false);
  let error = $state('');

  const spineColors = ['#6d4c41', '#455a64', '#5d4037', '#37474f', '#4e342e', '#263238', '#795548'];

  async function loadLibraries(): Promise<void> {
    try {
      const r = await api.libraries();
      libraries = r.libraries ?? [];
      if (libraries.length && !currentLib) currentLib = libraries[0].id;
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  async function loadBooks(lib: string, s: string): Promise<void> {
    if (!lib) return;
    loading = true;
    error = '';
    try {
      const r = await api.books(lib, { q, sort: s, limit: '200' });
      books = r.books ?? [];
      total = r.total ?? books.length;
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
    loading = false;
  }

  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  function onSearch(): void {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => loadBooks(currentLib, sort), 250);
  }

  $effect(() => {
    loadLibraries();
  });
  $effect(() => {
    const lib = currentLib;
    const s = sort;
    loadBooks(lib, s);
  });

  const modes: ViewMode[] = ['list', 'grid', 'shelves', 'carousel'];
  function authorLine(b: any): string {
    return (b.authors ?? []).join(', ');
  }
</script>

<section class="browse">
  <div class="toolbar">
    <select bind:value={currentLib} aria-label={$t('libraries')}>
      {#each libraries as lib (lib.id)}
        <option value={lib.id}>{lib.name}</option>
      {/each}
    </select>

    <input class="search" type="search" placeholder={$t('search')} bind:value={q} oninput={onSearch} />

    <select bind:value={sort} aria-label={$t('sort')}>
      <option value="title">{$t('sort_title')}</option>
      <option value="recent">{$t('sort_recent')}</option>
      <option value="series">{$t('sort_series')}</option>
    </select>

    <div class="modes">
      {#each modes as m (m)}
        <button class={mode === m ? 'active' : ''} onclick={() => (mode = m)}>{$t('view_' + m)}</button>
      {/each}
    </div>
  </div>

  {#if error}<p class="error">{error}</p>{/if}
  {#if loading}
    <p class="muted">{$t('loading')}</p>
  {:else if libraries.length === 0}
    <p class="muted">{$t('no_libraries')}</p>
  {:else if books.length === 0}
    <p class="muted">{$t('no_books')}</p>
  {:else if mode === 'shelves'}
    <div class="shelf">
      {#each books as b, i (b.id)}
        <button
          class="spine"
          style="background:{spineColors[i % spineColors.length]}; height:{150 + ((b.title.length * 7) % 90)}px"
          onclick={() => onOpen(b.id)}
          title={b.title}
        >
          <span>{b.title}</span>
        </button>
      {/each}
    </div>
  {:else}
    <div class="books books--{mode}">
      {#each books as b (b.id)}
        <button class="card" onclick={() => onOpen(b.id)}>
          <Cover bookId={b.id} hasCover={b.has_cover} alt={b.title} />
          <div class="card__meta">
            <span class="card__title">{b.title}</span>
            <span class="card__authors">{authorLine(b)}</span>
          </div>
        </button>
      {/each}
    </div>
  {/if}
</section>
