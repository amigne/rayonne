<script lang="ts">
  import { api, type Shop } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';

  // How many books that no library has are recommended, and where to find them.
  let source = $state<string | null>(null);
  let share = $state(0);
  let shops = $state<Shop[] | null>(null);
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => [share, shops]);

  function show(settings: { source: string | null; share: number; shops: Shop[] }): void {
    ({ source, share, shops } = settings);
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetAbsent()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    busy = true;
    saved = false;
    error = '';
    try {
      show(await api.adminSetAbsent({ share, shops: shops ?? [] }));
      saved = true;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

<h3>{$t('absent_settings')}</h3>
{#if shops}
  <form onsubmit={save} oninput={() => (saved = false)}>
    <p class="muted">{$t('absent_settings_hint')}</p>
    {#if !source}<p class="muted">{$t('absent_no_source')}</p>{/if}
    <label class="share">
      <span>{$t('absent_share')}</span>
      <input type="number" min="0" max="100" step="1" required bind:value={share} />
    </label>
    <fieldset>
      <legend>{$t('shops')}</legend>
      <p class="muted">{$t('shops_hint')}</p>
      {#each shops as shop, i (shop)}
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
      {/each}
      <button type="button" onclick={() => shops!.push({ name: '', url: '', enabled: true })}>
        {$t('shop_add')}
      </button>
    </fieldset>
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
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-width: 40rem;
  }
  .share input {
    width: 6rem;
  }
  fieldset {
    display: flex;
    flex-direction: column;
    align-items: start;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: 0;
  }
  .shop {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    width: 100%;
  }
  .name {
    flex: 1 1 7rem;
    min-width: 0;
  }
  .url {
    flex: 4 1 14rem;
    min-width: 0;
  }
  legend {
    padding: 0;
  }
  label span,
  legend,
  .muted {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .error {
    margin: 0;
  }
</style>
