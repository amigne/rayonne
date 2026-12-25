<script lang="ts">
  import { api, type Account, type User } from '../lib/api';
  import AccountDialog from './AccountDialog.svelte';
  import RegistrationSettings from './RegistrationSettings.svelte';
  import type { Library } from '../lib/browse.svelte';
  import { explain, t } from '../lib/i18n';
  import AiSettings from './AiSettings.svelte';
  import AuditLog from './AuditLog.svelte';
  import AbsentSettings from './AbsentSettings.svelte';
  import LibraryMembers from './LibraryMembers.svelte';
  import SourceSettings from './SourceSettings.svelte';

  let { user, onBack }: { user: User; onBack: () => void } = $props();

  let users = $state<Account[]>([]);
  let adminLibs = $state<Library[]>([]);
  let selectedLib = $state('');
  let error = $state('');
  let editing = $state<Account | null>(null);

  function fail(e: unknown): void {
    error = $explain(e);
  }

  async function loadUsers(): Promise<void> {
    if (!user.is_global_admin) return;
    try {
      const r = await api.adminUsers();
      users = r.users ?? [];
    } catch (e) {
      fail(e);
    }
  }

  async function loadLibs(): Promise<void> {
    try {
      const r = await api.libraries();
      adminLibs = (r.libraries ?? []).filter((l) => l.role === 'admin');
      if (!adminLibs.some((l) => l.id === selectedLib)) selectedLib = adminLibs[0]?.id ?? '';
    } catch (e) {
      fail(e);
    }
  }

  // --- Invitations (admin global) ---
  let invEmail = $state('');
  let invAdmin = $state(false);
  let invLib = $state('');
  let invRole = $state<'read' | 'read_write' | 'admin'>('read');
  let invDownload = $state(false);
  let invBusy = $state(false);
  let invResult = $state('');

  async function sendInvite(e: Event): Promise<void> {
    e.preventDefault();
    if (invBusy || !invEmail.trim()) return;
    invBusy = true;
    error = '';
    invResult = '';
    try {
      const r = await api.createInvitation({
        email: invEmail.trim(),
        is_global_admin: invAdmin,
        library_id: invLib || undefined,
        role: invLib ? invRole : undefined,
        can_download: invDownload,
      });
      invResult = r.accept_url ?? '';
      invEmail = '';
      invAdmin = false;
      invLib = '';
      invRole = 'read';
      invDownload = false;
    } catch (e) {
      fail(e);
    }
    invBusy = false;
  }

  // --- Configuration SMTP (admin global) ---
  let smtp = $state({
    smtp_host: '',
    smtp_port: '',
    smtp_username: '',
    smtp_from: '',
    smtp_password_set: false,
  });
  let smtpPassword = $state('');
  let smtpBusy = $state(false);
  let smtpSaved = $state(false);

  async function loadSmtp(): Promise<void> {
    if (!user.is_global_admin) return;
    try {
      const r = await api.adminGetSmtp();
      smtp = {
        smtp_host: r.smtp_host ?? '',
        smtp_port: r.smtp_port ?? '',
        smtp_username: r.smtp_username ?? '',
        smtp_from: r.smtp_from ?? '',
        smtp_password_set: !!r.smtp_password_set,
      };
    } catch (e) {
      fail(e);
    }
  }

  async function saveSmtp(e: Event): Promise<void> {
    e.preventDefault();
    smtpBusy = true;
    error = '';
    smtpSaved = false;
    try {
      const payload: Record<string, string> = {
        smtp_host: smtp.smtp_host ?? '',
        smtp_port: smtp.smtp_port ?? '',
        smtp_username: smtp.smtp_username ?? '',
        smtp_from: smtp.smtp_from ?? '',
      };
      if (smtpPassword) payload.smtp_password = smtpPassword;
      const r = await api.adminSetSmtp(payload);
      smtp = {
        smtp_host: r.smtp_host ?? '',
        smtp_port: r.smtp_port ?? '',
        smtp_username: r.smtp_username ?? '',
        smtp_from: r.smtp_from ?? '',
        smtp_password_set: !!r.smtp_password_set,
      };
      smtpPassword = '';
      smtpSaved = true;
    } catch (e) {
      fail(e);
    }
    smtpBusy = false;
  }

  $effect(() => {
    loadUsers();
    loadLibs();
    loadSmtp();
  });
</script>

<section class="admin">
  <div class="admin__head">
    <button onclick={onBack}>← {$t('back')}</button>
    <h2>{$t('admin')}</h2>
  </div>

  {#if error}<p class="error">{error}</p>{/if}

  {#if user.is_global_admin}
    <h3>{$t('admin_accounts')}</h3>
    <table class="grid">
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
  {/if}

  <h3>{$t('admin_access')}</h3>
  {#if adminLibs.length === 0}
    <p class="muted">{$t('no_admin_libraries')}</p>
  {:else}
    <select bind:value={selectedLib} aria-label={$t('libraries')}>
      {#each adminLibs as lib (lib.id)}
        <option value={lib.id}>{lib.name}</option>
      {/each}
    </select>

    <LibraryMembers
      libraryId={selectedLib}
      suggestions={users.map((u) => u.email)}
      onChanged={loadLibs}
    />
  {/if}

  {#if user.is_global_admin}
    <h3>{$t('invitations')}</h3>
    <form class="add" onsubmit={sendInvite}>
      <input
        type="email"
        bind:value={invEmail}
        placeholder={$t('account_email')}
        required
        autocomplete="off"
      />
      <label class="dl">
        <input type="checkbox" bind:checked={invAdmin} />
        {$t('global_admin')}
      </label>
      <select bind:value={invLib} aria-label={$t('libraries')}>
        <option value="">{$t('no_library')}</option>
        {#each adminLibs as lib (lib.id)}
          <option value={lib.id}>{lib.name}</option>
        {/each}
      </select>
      {#if invLib}
        <select bind:value={invRole}>
          <option value="read">{$t('role_read')}</option>
          <option value="read_write">{$t('role_read_write')}</option>
          <option value="admin">{$t('role_admin')}</option>
        </select>
        <label class="dl">
          <input type="checkbox" bind:checked={invDownload} />
          {$t('can_download')}
        </label>
      {/if}
      <button type="submit" class="primary" disabled={invBusy || !invEmail.trim()}>
        {$t('send_invite')}
      </button>
    </form>
    {#if invResult}
      <p class="muted">{$t('invite_sent')} <code>{invResult}</code></p>
    {/if}

    <RegistrationSettings />

    <h3>{$t('smtp_settings')}</h3>
    <form class="smtp" onsubmit={saveSmtp}>
      <label>
        <span>{$t('smtp_host')}</span><input bind:value={smtp.smtp_host} autocomplete="off" />
      </label>
      <label>
        <span>{$t('smtp_port')}</span><input bind:value={smtp.smtp_port} autocomplete="off" />
      </label>
      <label>
        <span>{$t('smtp_username')}</span><input
          bind:value={smtp.smtp_username}
          autocomplete="off"
        />
      </label>
      <label>
        <span>{$t('smtp_from')}</span><input bind:value={smtp.smtp_from} autocomplete="off" />
      </label>
      <label>
        <span>{$t('smtp_password')} {smtp.smtp_password_set ? '✓' : ''}</span>
        <input
          type="password"
          bind:value={smtpPassword}
          placeholder={$t('leave_blank_keep')}
          autocomplete="new-password"
        />
      </label>
      <p class="muted smtp__hint">{$t('smtp_hint')}</p>
      <button type="submit" class="primary" disabled={smtpBusy}>{$t('save')}</button>
      {#if smtpSaved}<span class="ok">{$t('saved')}</span>{/if}
    </form>

    <SourceSettings />

    <AbsentSettings />

    <AiSettings />

    <h3>{$t('audit')}</h3>
    <AuditLog />
  {/if}
</section>

{#if editing}
  <AccountDialog
    account={editing}
    own={editing.id === user.id}
    onClose={() => (editing = null)}
    onChanged={() => {
      editing = null;
      loadUsers();
      // Some may have been deleted with the account.
      loadLibs();
    }}
  />
{/if}

<style>
  .off td {
    color: var(--muted);
  }
  .act {
    text-align: right !important;
  }
  .admin {
    max-width: 50rem;
    margin: 0 auto;
    padding: var(--space-4);
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .admin__head {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .admin__head h2 {
    margin: 0;
  }
  h3 {
    margin: var(--space-2) 0 0;
  }
  .grid {
    width: 100%;
    border-collapse: collapse;
  }
  .grid th,
  .grid td {
    padding: var(--space-2) var(--space-2);
    border-bottom: 1px solid var(--line);
    text-align: left;
    vertical-align: middle;
    /* A long address must not make the page wider than a phone. */
    overflow-wrap: anywhere;
  }
  .add {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  .add .dl {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  .error {
    color: var(--danger);
  }
  .smtp {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-width: 26rem;
  }
  .smtp label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .smtp label span {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .smtp__hint {
    font-size: var(--text-sm);
  }
  .ok {
    color: var(--ink);
    font-weight: var(--weight-medium);
  }
  code {
    word-break: break-all;
  }
</style>
