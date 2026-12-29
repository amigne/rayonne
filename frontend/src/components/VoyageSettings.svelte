<script lang="ts">
  import { api, type AiSettings } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';
  import SecretField from './SecretField.svelte';

  let settings = $state<AiSettings | null>(null);
  let model = $state('');
  let key = $state('');
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => [model, key]);

  function show(s: AiSettings): void {
    settings = s;
    model = s.voyage_model ?? '';
    key = '';
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetAi()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  /** Then shows what the server has, or only `keeps` what is typed. */
  async function change(
    to: { voyage_api_key?: string; voyage_model?: string },
    keeps = false,
  ): Promise<void> {
    busy = true;
    saved = false;
    error = '';
    try {
      const now = await api.adminSetAi(to);
      if (keeps) settings = now;
      else show(now);
      saved = !keeps;
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }

  function save(e: Event): void {
    e.preventDefault();
    change({ voyage_model: model, ...(key && { voyage_api_key: key }) });
  }
</script>

<h3>{$t('voyage_settings')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if settings}
  <form onsubmit={save}>
    <p class="muted">{$t('voyage_hint')}</p>
    <SecretField label={$t('voyage_key')} saved={settings.voyage_key_set} bind:value={key} />
    <label>
      <span>{$t('voyage_model')}</span>
      <input bind:value={model} placeholder="voyage-4-nano" autocomplete="off" />
    </label>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      {#if settings.voyage_key_set}
        <button
          type="button"
          class="ghost"
          onclick={() => change({ voyage_api_key: '' }, true)}
          disabled={busy}
        >
          {$t('ai_remove_key')}
        </button>
      {/if}
      <span role="status">
        {#if saved}<strong>{$t('saved')}.</strong>{/if}
        {$t(`embeddings_${settings.embeddings ?? 'none'}`)}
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
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
</style>
