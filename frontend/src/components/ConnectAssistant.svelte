<script lang="ts">
  import { api, type User } from '../lib/api';
  import type { Library } from '../lib/browse.svelte';
  import { SAFE, type ConnectRequest } from '../lib/connect';
  import { explain, fill, t } from '../lib/i18n';
  import { ENDS, endOf, type End, type Right } from '../lib/tokens';
  import TokenRights from './TokenRights.svelte';

  // Asks a person whether an assistant can use their libraries. Nothing is sent to it before.
  let {
    asked,
    user,
    onLogout,
  }: { asked: Record<string, string>; user: User; onLogout: () => void } = $props();

  let request = $state<ConnectRequest>();
  let libraries = $state<Library[]>([]);
  let rights = $state<Right[]>([...SAFE]);
  let chosen = $state<string[] | null>(null);
  let end = $state<End>('365');
  let lastDay = $state('');
  let busy = $state(false);
  let error = $state('');

  $effect(() => {
    Promise.all([api.connectRequest(asked), api.libraries()])
      .then(([found, mine]) => {
        libraries = mine.libraries;
        request = found;
      })
      .catch((e) => (error = $explain(e)));
  });

  async function answer(accepts: boolean): Promise<void> {
    busy = true;
    error = '';
    try {
      const expires_at = accepts ? endOf(end, lastDay) : null;
      const given = accepts ? { rights, libraries: chosen, expires_at } : null;
      const { redirect } = await api.connectDecision(user.id, asked, given);
      // Stays busy: the page of the assistant comes.
      window.location.assign(redirect);
    } catch (e) {
      error = $explain(e);
      busy = false;
    }
  }

  function accept(e: SubmitEvent): void {
    e.preventDefault();
    void answer(true);
  }
</script>

<section class="connect" aria-labelledby="connect-title">
  <h1 id="connect-title">{$t('connect_title')}</h1>
  {#if request}
    <p class="who">{$fill($t('connect_who'), { name: request.name })}</p>
    <dl>
      <dt>{$t('connect_domain')}</dt>
      <dd>{request.domain}</dd>
      <dt>{$t('connect_destination')}</dt>
      <dd>{request.destination ?? $t('connect_here')}</dd>
      <dt>{$t('connect_account')}</dt>
      <dd>
        {user.email}
        <button type="button" onclick={onLogout}>{$t('connect_other_account')}</button>
      </dd>
    </dl>
    {#if request.refused}
      {const refused = $derived(request.refused)}
      <p class="error" role="alert">{$t('connect_invalid')} {refused.reason}</p>
      <button type="button" onclick={() => window.location.assign(refused.redirect)}>
        {$t('connect_return')}
      </button>
    {:else}
      <p class="warning">{$t('connect_unverified')}</p>
      {#if request.destination === null}
        <p class="warning">{$t('connect_here_hint')}</p>
      {/if}
      <p>{$t('mcp_privacy')}</p>
      <form onsubmit={accept}>
        <TokenRights
          bind:rights
          bind:chosen
          {libraries}
          allowed={request.rights}
          safe={SAFE}
          asked={request.asked}
        />
        <label for="connect-end">{$t('token_end')}</label>
        <div class="row">
          <select id="connect-end" bind:value={end}>
            {#each ENDS as choice (choice)}
              <option value={choice}>{$t(`token_end_${choice}`)}</option>
            {/each}
          </select>
          {#if end === 'date'}
            <input type="date" bind:value={lastDay} required aria-label={$t('token_end_date')} />
          {/if}
        </div>
        <div class="row">
          <button
            type="submit"
            class="primary"
            disabled={busy || !rights.length || chosen?.length === 0}
          >
            {$t('connect_accept')}
          </button>
          <button type="button" disabled={busy} onclick={() => answer(false)}>
            {$t('connect_refuse')}
          </button>
        </div>
      </form>
    {/if}
  {:else if !error}
    <p class="muted">{$t('loading')}</p>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  .connect {
    max-width: 36rem;
    margin: var(--space-5) auto;
    padding: var(--space-5);
    border: 1px solid var(--line);
    border-radius: var(--radius-lg);
    background: var(--surface);
  }
  h1 {
    margin: 0 0 var(--space-3);
    font-family: var(--font-serif);
    font-size: var(--text-2xl);
    font-weight: var(--weight-medium);
  }
  p {
    margin: 0 0 var(--space-3);
  }
  .who,
  dd {
    overflow-wrap: anywhere;
  }
  dt {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  dd {
    margin: 0 0 var(--space-2);
  }
  .warning {
    padding: var(--space-2) var(--space-3);
    border-left: 3px solid var(--danger);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
    margin-bottom: var(--space-3);
  }
</style>
