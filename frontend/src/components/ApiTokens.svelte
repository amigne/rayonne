<script lang="ts">
  import { api, type ApiToken } from '../lib/api';
  import { explain, locale, t } from '../lib/i18n';
  import CopyButton from './CopyButton.svelte';

  let { email }: { email: string } = $props();

  let tokens = $state<ApiToken[]>([]);
  let name = $state('');
  let created = $state<{ id: string; name: string; token: string } | null>(null);
  let revoking = $state('');
  let busy = $state(false);
  let error = $state('');

  const catalogue = `${location.origin}/api/opds`;
  const day = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium' }));

  async function act(action: () => Promise<void>): Promise<void> {
    busy = true;
    error = '';
    try {
      await action();
      tokens = (await api.tokens()).tokens.filter((token) => !token.revoked);
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }

  $effect(() => {
    act(async () => {});
  });

  function create(e: SubmitEvent): void {
    e.preventDefault();
    act(async () => {
      created = await api.createToken(name);
      name = '';
    });
  }

  function revoke(id: string): void {
    act(async () => {
      await api.revokeToken(id);
      if (created?.id === id) created = null;
      revoking = '';
    });
  }
</script>

<section aria-labelledby="api-tokens">
  <h3 id="api-tokens">{$t('tokens')}</h3>
  <p class="muted">{$t('tokens_hint')}</p>

  {#if tokens.length}
    <ul>
      {#each tokens as token (token.id)}
        <li>
          <div class="what">
            <span class="name">{token.name}</span>
            <span class="muted small">
              {$t('token_created')}
              {day.format(new Date(token.created_at))} ·
              {#if token.last_used_at}
                {$t('token_used')} {day.format(new Date(token.last_used_at))}
              {:else}
                {$t('token_never_used')}
              {/if}
            </span>
          </div>
          {#if revoking === token.id}
            <button type="button" class="danger" disabled={busy} onclick={() => revoke(token.id)}>
              {$t('token_revoke_confirm')}
            </button>
            <button type="button" onclick={() => (revoking = '')}>{$t('cancel')}</button>
          {:else}
            <button
              type="button"
              aria-label={`${$t('token_revoke')} ${token.name}`}
              onclick={() => (revoking = token.id)}
            >
              {$t('token_revoke')}
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}

  {#if created}
    <div class="new" role="status">
      <p>{$t('token_once')} <strong>{created.name}</strong></p>
      <code>{created.token}</code>
      <CopyButton text={created.token} />
    </div>
  {/if}

  <form onsubmit={create}>
    <label for="token-name">{$t('token_name')}</label>
    <div class="row">
      <input
        id="token-name"
        bind:value={name}
        maxlength="100"
        required
        placeholder={$t('token_example')}
      />
      <button type="submit" disabled={busy}>{$t('token_create')}</button>
    </div>
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <details>
    <summary>{$t('opds')}</summary>
    <p>{$t('opds_hint')}</p>
    <dl>
      <dt>{$t('opds_address')}</dt>
      <dd><code>{catalogue}</code> <CopyButton text={catalogue} /></dd>
      <dt>{$t('opds_user')}</dt>
      <dd><code>{email}</code></dd>
      <dt>{$t('password')}</dt>
      <dd>{$t('opds_password')}</dd>
    </dl>
    <p class="muted">{$t('opds_rights')}</p>
  </details>
</section>

<style>
  section {
    margin-top: var(--space-4);
    padding-top: var(--space-4);
    border-top: 1px solid var(--line);
  }
  h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-md, 1rem);
  }
  p {
    margin: 0 0 var(--space-2);
  }
  ul {
    margin: 0 0 var(--space-3);
    padding: 0;
    list-style: none;
  }
  li,
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  li {
    padding: var(--space-2) 0;
    border-bottom: 1px solid var(--line);
  }
  .what {
    display: flex;
    flex: 1 1 10rem;
    flex-direction: column;
    min-width: 0;
  }
  .name,
  code {
    overflow-wrap: anywhere;
  }
  .small {
    font-size: var(--text-sm);
  }
  .danger {
    color: var(--danger);
  }
  .new {
    margin-bottom: var(--space-3);
    padding: var(--space-3);
    border: 1px solid var(--accent);
    border-radius: var(--radius-sm);
  }
  .new code {
    display: block;
    margin-bottom: var(--space-2);
    user-select: all;
  }
  input {
    flex: 1;
    min-width: 0;
  }
  details {
    margin-top: var(--space-3);
  }
  dt {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  dd {
    margin: 0 0 var(--space-2);
  }
</style>
