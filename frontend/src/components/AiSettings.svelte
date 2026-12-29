<script lang="ts">
  import { api, type AiSettings, type Provider } from '../lib/api';
  import { explain, locale, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';
  import SecretField from './SecretField.svelte';

  let settings = $state<AiSettings | null>(null);
  let provider = $state<Provider>('anthropic');
  let url = $state('');
  let model = $state('');
  let key = $state('');
  /** In US dollars for a million tokens. */
  let price = $state<{ input: number | null; output: number | null }>({
    input: null,
    output: null,
  });
  let limits = $state<AiSettings['limits']>({ user: null, server: null });
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => [
    provider,
    url,
    model,
    key,
    price.input ?? null,
    price.output ?? null,
    limits.user ?? null,
    limits.server ?? null,
  ]);

  const keySet = $derived(settings?.[`${provider}_key_set`]);

  function show(s: AiSettings): void {
    settings = s;
    provider = s.provider;
    url = s.openai_url ?? '';
    limits = { ...s.limits };
    pick();
    draft.saved();
  }

  /** Each provider has its own key and model. */
  function pick(): void {
    if (!settings) return;
    model = settings[`${provider}_model`] ?? '';
    showPrice();
    key = '';
  }

  /** What the server knows of the price, which is only that of the model in use. */
  const knownPrice = $derived(
    settings &&
      provider === settings.provider &&
      model.trim() === (settings[`${provider}_model`] ?? '')
      ? settings.price
      : null,
  );
  const priced = $derived(price.input != null || price.output != null);
  function showPrice(): void {
    price = { input: null, output: null, ...knownPrice };
  }

  $effect(() => {
    api
      .adminGetAi()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    busy = true;
    saved = false;
    error = '';
    try {
      const change: Record<string, unknown> = {
        provider,
        [`${provider}_model`]: model,
        limits: { user: limits.user ?? null, server: limits.server ?? null },
      };
      if (provider === 'openai') change.openai_url = url;
      if (priced) change.price = { ...price };
      else if (knownPrice) change.price = null;
      if (key) change[`${provider}_api_key`] = key;
      show(await api.adminSetAi(change));
      saved = true;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }

  async function removeKey(): Promise<void> {
    busy = true;
    error = '';
    try {
      settings = await api.adminSetAi({ [`${provider}_api_key`]: '' });
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

<h3>{$t('ai_settings')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if settings}
  <form onsubmit={save}>
    <p class="muted">{$t('ai_settings_hint')}</p>
    <label>
      <span>{$t('ai_provider')}</span>
      <select bind:value={provider} onchange={pick}>
        <option value="anthropic">Anthropic</option>
        <option value="openai">{$t('ai_provider_openai')}</option>
      </select>
    </label>
    {#if provider === 'openai'}
      <label>
        <span>{$t('ai_url')}</span>
        <input
          type="url"
          bind:value={url}
          placeholder="https://api.openai.com/v1"
          autocomplete="off"
        />
      </label>
    {/if}
    <label>
      <span>{$t('ai_model')}</span>
      <input
        bind:value={model}
        oninput={showPrice}
        placeholder={provider === 'anthropic' ? 'claude-haiku-5-5' : ''}
        autocomplete="off"
      />
    </label>
    <SecretField label={$t('ai_key')} saved={!!keySet} bind:value={key} />
    <fieldset>
      <legend>{$t('ai_price')}</legend>
      <label>
        <span>{$t('ai_price_input')}</span>
        <input type="number" min="0" step="any" required={priced} bind:value={price.input} />
      </label>
      <label>
        <span>{$t('ai_price_output')}</span>
        <input type="number" min="0" step="any" required={priced} bind:value={price.output} />
      </label>
    </fieldset>
    <fieldset>
      <legend>{$t('ai_limits')}</legend>
      <label>
        <span>{$t('ai_limit_user')}</span>
        <input type="number" min="0" step="1" bind:value={limits.user} />
      </label>
      <label>
        <span>{$t('ai_limit_server')}</span>
        <input type="number" min="0" step="1" bind:value={limits.server} />
      </label>
    </fieldset>
    <p class="muted">
      {$t('ai_used')}
      {new Intl.NumberFormat($locale).format(settings.used)}
    </p>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      {#if keySet}
        <button type="button" class="ghost" onclick={removeKey} disabled={busy}>
          {$t('ai_remove_key')}
        </button>
      {/if}
      <span role="status">
        {#if saved}<strong>{$t('saved')}.</strong>{/if}
        {settings.ready ? $t('ai_ready') : $t('ai_not_ready')}
      </span>
    </div>
  </form>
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
    max-width: 26rem;
  }
  label {
    gap: var(--space-1);
  }
  label span,
  .muted {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  fieldset {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-2);
    min-width: 0;
    margin: 0;
    padding: 0;
    border: none;
  }
  legend {
    padding: 0 0 var(--space-1);
    font-size: var(--text-sm);
    color: var(--muted);
  }
  fieldset input {
    width: 100%;
    min-width: 0;
    box-sizing: border-box;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
</style>
