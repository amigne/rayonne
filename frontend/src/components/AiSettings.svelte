<script lang="ts">
  import { api } from '../lib/api';
  import { explain, t } from '../lib/i18n';

  let settings = $state<any>(null);
  let provider = $state('anthropic');
  let url = $state('');
  let model = $state('');
  let key = $state('');
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');

  const keySet = $derived(settings?.[`${provider}_key_set`]);

  function show(s: any): void {
    settings = s;
    provider = s.provider;
    url = s.openai_url ?? '';
    pick();
  }

  /** Each provider has its own key and model. */
  function pick(): void {
    model = settings[`${provider}_model`] ?? '';
    key = '';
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
      const change: Record<string, string> = { provider, [`${provider}_model`]: model };
      if (provider === 'openai') change.openai_url = url;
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
        <input type="url" bind:value={url} placeholder="https://api.openai.com/v1" autocomplete="off" />
      </label>
    {/if}
    <label>
      <span>{$t('ai_model')}</span>
      <input
        bind:value={model}
        placeholder={provider === 'anthropic' ? 'claude-haiku-5-5' : ''}
        autocomplete="off"
      />
    </label>
    <label>
      <span>{$t('ai_key')} {keySet ? '✓' : ''}</span>
      <input
        type="password"
        bind:value={key}
        placeholder={keySet ? $t('leave_blank_keep') : ''}
        autocomplete="new-password"
      />
    </label>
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
    margin: 0.5rem 0 0;
  }
  form,
  label {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    max-width: 26rem;
  }
  label {
    gap: 0.25rem;
  }
  label span,
  .muted {
    margin: 0;
    font-size: 0.82rem;
    color: var(--muted);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
  }
  .error {
    color: var(--danger);
  }
</style>
