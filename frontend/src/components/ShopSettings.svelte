<script lang="ts">
  import { api, type AbsentSettings, type Shop } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';
  import LanguagesInput from './LanguagesInput.svelte';

  // The sites where books can be looked for, those of the libraries and the others.
  let shops = $state<Shop[] | null>(null);
  let known = $state.raw<Shop[]>([]);
  let chosen = $state('');
  let inputs = $state<(LanguagesInput | undefined)[]>([]);
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => shops);

  const server = (url: string): string =>
    URL.canParse(url) ? new URL(url).hostname.replace(/^www\./, '') : '';
  /** Known sites that are not in the list yet. */
  const others = $derived(
    known.filter(({ url }) => !shops?.some((shop) => server(shop.url) === server(url))),
  );

  function show(settings: AbsentSettings): void {
    ({ shops, known } = settings);
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetAbsent()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  function add(shop: Shop): void {
    shops!.push({ ...shop, languages: [...shop.languages] });
    chosen = '';
    saved = false;
  }

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    // What is still being typed counts, unless it is not a language.
    if (!shops || !inputs.every((input) => input?.commit() ?? true)) return;
    busy = true;
    saved = false;
    error = '';
    try {
      show(await api.adminSetAbsent({ shops }));
      saved = true;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

<h3>{$t('shops')}</h3>
{#if shops}
  <form onsubmit={save} oninput={() => (saved = false)}>
    <p class="muted">{$t('shops_use')}</p>
    <p class="muted">{$t('shops_hint')}</p>
    <ul>
      {#each shops as shop, i (shop)}
        <li>
          <div class="shop">
            <input
              type="checkbox"
              bind:checked={shop.enabled}
              aria-label="{$t('shop_enabled')} {shop.name}"
            />
            <input
              class="name"
              bind:value={shop.name}
              required
              maxlength="40"
              placeholder={$t('shop_name')}
              aria-label={$t('shop_name')}
            />
            <input
              class="url"
              bind:value={shop.url}
              required
              maxlength="500"
              placeholder="https://…{'{query}'}"
              aria-label="{$t('shop_url')} {shop.name}"
            />
            <button
              type="button"
              class="ghost"
              aria-label="{$t('delete')} {shop.name}"
              title={$t('delete')}
              onclick={() => {
                shops!.splice(i, 1);
                saved = false;
              }}
            >
              ×
            </button>
          </div>
          <LanguagesInput
            bind:this={inputs[i]}
            label={$t('shop_languages')}
            bind:values={shop.languages}
          />
        </li>
      {/each}
    </ul>
    <div class="add">
      {#if others.length}
        <label>
          <span>{$t('shop_known')}</span>
          <select bind:value={chosen}>
            <option value="">…</option>
            {#each others as shop (shop.name)}<option>{shop.name}</option>{/each}
          </select>
        </label>
        <button
          type="button"
          disabled={!chosen}
          onclick={() => {
            const shop = others.find(({ name }) => name === chosen);
            if (shop) add(shop);
          }}
        >
          {$t('add')}
        </button>
      {/if}
      <button
        type="button"
        onclick={() => add({ name: '', url: '', enabled: true, languages: [] })}
      >
        {$t('shop_add')}
      </button>
    </div>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      <span role="status">{saved ? $t('saved') : ''}</span>
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
{:else if error}
  <p class="error" role="alert">{error}</p>
{/if}

<style>
  h3 {
    margin: var(--space-2) 0 0;
  }
  form,
  ul,
  li,
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  form {
    max-width: 40rem;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: var(--space-3) 0;
    border-bottom: 1px solid var(--line);
  }
  .shop {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .name {
    flex: 1 1 7rem;
    min-width: 0;
  }
  .url {
    flex: 4 1 14rem;
    min-width: 0;
  }
  .add,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--space-2);
  }
  .actions {
    align-items: center;
  }
  label span,
  .muted {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .error {
    margin: 0;
  }
</style>
