<script lang="ts">
  import { api, type Account, type User } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import AccountDialog from './AccountDialog.svelte';
  import WaitingInvitations from './WaitingInvitations.svelte';

  let { user }: { user: User } = $props();

  let users = $state<Account[] | null>(null);
  let editing = $state<Account | null>(null);
  let error = $state('');

  async function load(): Promise<void> {
    error = '';
    try {
      users = (await api.adminUsers()).users;
    } catch (e) {
      error = $explain(e);
    }
  }
  $effect(() => void load());
</script>

<h3>{$t('admin_accounts')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if users}
  <table>
    <thead>
      <tr>
        <th>{$t('account_email')}</th>
        <th>{$t('global_admin')}</th>
        <th aria-label={$t('account_actions')}></th>
      </tr>
    </thead>
    <tbody>
      {#each users as u (u.id)}
        <tr class={{ off: !u.active }}>
          <td>
            {u.email}
            {#if u.name}<span class="muted">{u.name}</span>{/if}
            {#if !u.active}<strong>({$t('account_off')})</strong>{/if}
          </td>
          <td>{u.is_global_admin ? '✓' : '—'}</td>
          <td class="act">
            <button
              class="ghost"
              aria-label="{$t('account_edit')} {u.email}"
              onclick={() => (editing = u)}
            >
              {$t('account_edit_short')}
            </button>
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
{:else if !error}
  <p class="muted">{$t('loading')}</p>
{/if}

<WaitingInvitations />

{#if editing}
  <AccountDialog
    account={editing}
    own={editing.id === user.id}
    onClose={() => (editing = null)}
    onChanged={(id, now) => {
      if (editing?.id === id) editing = now ?? null;
      void load();
    }}
  />
{/if}

<style>
  table {
    width: 100%;
    border-collapse: collapse;
  }
  th,
  td {
    padding: var(--space-2);
    border-bottom: 1px solid var(--line);
    text-align: left;
    vertical-align: middle;
    overflow-wrap: anywhere;
  }
  .off td {
    color: var(--muted);
  }
  .act {
    text-align: right;
    white-space: nowrap;
    overflow-wrap: normal;
  }
</style>
