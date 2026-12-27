<script lang="ts">
  import { api, type McpSettings } from '../lib/api';
  import type { SignIn } from '../lib/connect';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';
  import CopyButton from './CopyButton.svelte';

  let enabled = $state<boolean>();
  let signIn = $state(false);
  let status = $state<SignIn>();
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => [enabled, signIn]);
  const server = `${location.origin}/api/mcp`;

  function show(settings: McpSettings): void {
    enabled = settings.enabled;
    signIn = settings.sign_in;
    status = settings.sign_in_status;
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetMcp()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  async function save(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    saved = false;
    error = '';
    try {
      show(await api.adminSetMcp(enabled === true, signIn));
      saved = true;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

<h3>{$t('mcp')}</h3>
{#if enabled !== undefined}
  <form onsubmit={save} oninput={() => (saved = false)}>
    <p class="muted">{$t('mcp_settings_hint')}</p>
    <label>
      <input type="checkbox" bind:checked={enabled} />
      {$t('mcp_enable')}
    </label>
    <label>
      <input type="checkbox" bind:checked={signIn} disabled={!enabled} />
      {$t('sign_in_enable')}
    </label>
    <p class="muted">{$t('sign_in_hint')}</p>
    {#if status === 'no_address'}<p class="error">{$t('sign_in_no_address')}</p>{/if}
    <p class="address">
      <span class="muted">{$t('mcp_address')}</span>
      <code>{server}</code>
      <CopyButton text={server} />
    </p>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      <span role="status">{saved ? $t('saved') : ''}</span>
    </div>
  </form>
{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h3 {
    margin: var(--space-2) 0 0;
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-width: 40rem;
  }
  .address,
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  p {
    margin: 0;
  }
  .muted {
    font-size: var(--text-sm);
  }
  code {
    overflow-wrap: anywhere;
  }
</style>
