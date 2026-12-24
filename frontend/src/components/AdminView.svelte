<script lang="ts">
  import { api, type User } from '../lib/api';
  import { t } from '../lib/i18n';
  import AiSettings from './AiSettings.svelte';
  import AuditLog from './AuditLog.svelte';
  import AbsentSettings from './AbsentSettings.svelte';
  import SourceSettings from './SourceSettings.svelte';

  let { user, onBack }: { user: User; onBack: () => void } = $props();

  let users = $state<any[]>([]);
  let adminLibs = $state<any[]>([]);
  let selectedLib = $state('');
  let members = $state<any[]>([]);
  let error = $state('');
  let busy = $state(false);

  // Formulaire d'ajout de membre.
  let addUserId = $state('');
  let addRole = $state<'read' | 'read_write' | 'admin'>('read');
  let addDownload = $state(false);

  function fail(e: unknown): void {
    error = e instanceof Error ? e.message : $t('error_generic');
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
      adminLibs = (r.libraries ?? []).filter((l: any) => l.role === 'admin');
      if (adminLibs.length && !selectedLib) selectedLib = adminLibs[0].id;
    } catch (e) {
      fail(e);
    }
  }

  async function loadMembers(lib: string): Promise<void> {
    members = [];
    if (!lib) return;
    try {
      const r = await api.members(lib);
      members = r.members ?? [];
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
  let smtp = $state<Record<string, any>>({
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
  $effect(() => {
    loadMembers(selectedLib);
  });

  async function saveMember(m: any): Promise<void> {
    busy = true;
    error = '';
    try {
      await api.shareLibrary(selectedLib, m.id, m.role, m.can_download);
    } catch (e) {
      fail(e);
    }
    busy = false;
  }

  async function removeMember(m: any): Promise<void> {
    busy = true;
    error = '';
    try {
      await api.removeMember(selectedLib, m.id);
      await loadMembers(selectedLib);
    } catch (e) {
      fail(e);
    }
    busy = false;
  }

  async function addMember(e: Event): Promise<void> {
    e.preventDefault();
    if (!addUserId || busy) return;
    busy = true;
    error = '';
    try {
      await api.shareLibrary(selectedLib, addUserId, addRole, addDownload);
      addUserId = '';
      addRole = 'read';
      addDownload = false;
      await loadMembers(selectedLib);
    } catch (e) {
      fail(e);
    }
    busy = false;
  }

  // Comptes pas encore membres de la bibliothèque sélectionnée.
  const candidates = $derived(users.filter((u) => !members.some((m) => m.id === u.id)));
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
        <tr><th>{$t('account_email')}</th><th>{$t('global_admin')}</th></tr>
      </thead>
      <tbody>
        {#each users as u (u.id)}
          <tr><td>{u.email}</td><td>{u.is_global_admin ? '✓' : '—'}</td></tr>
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

    <table class="grid">
      <thead>
        <tr>
          <th>{$t('account_email')}</th>
          <th>{$t('role')}</th>
          <th>{$t('can_download')}</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        {#each members as m (m.id)}
          <tr>
            <td>{m.email}</td>
            <td>
              <select bind:value={m.role}>
                <option value="read">{$t('role_read')}</option>
                <option value="read_write">{$t('role_read_write')}</option>
                <option value="admin">{$t('role_admin')}</option>
              </select>
            </td>
            <td><input type="checkbox" bind:checked={m.can_download} /></td>
            <td class="row-actions">
              <button onclick={() => saveMember(m)} disabled={busy}>{$t('save')}</button>
              <button onclick={() => removeMember(m)} disabled={busy}>{$t('delete')}</button>
            </td>
          </tr>
        {/each}
        {#if members.length === 0}
          <tr><td colspan="4" class="muted">—</td></tr>
        {/if}
      </tbody>
    </table>

    {#if user.is_global_admin}
      <form class="add" onsubmit={addMember}>
        <select bind:value={addUserId} aria-label={$t('select_user')}>
          <option value="" disabled>{$t('select_user')}</option>
          {#each candidates as u (u.id)}
            <option value={u.id}>{u.email}</option>
          {/each}
        </select>
        <select bind:value={addRole}>
          <option value="read">{$t('role_read')}</option>
          <option value="read_write">{$t('role_read_write')}</option>
          <option value="admin">{$t('role_admin')}</option>
        </select>
        <label class="dl"><input type="checkbox" bind:checked={addDownload} /> {$t('can_download')}</label>
        <button type="submit" class="primary" disabled={busy || !addUserId}>{$t('add_member')}</button>
      </form>
    {/if}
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
      <label class="dl"><input type="checkbox" bind:checked={invAdmin} /> {$t('global_admin')}</label>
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
        <label class="dl"><input type="checkbox" bind:checked={invDownload} /> {$t('can_download')}</label>
      {/if}
      <button type="submit" class="primary" disabled={invBusy || !invEmail.trim()}>
        {$t('send_invite')}
      </button>
    </form>
    {#if invResult}
      <p class="muted">{$t('invite_sent')} <code>{invResult}</code></p>
    {/if}

    <h3>{$t('smtp_settings')}</h3>
    <form class="smtp" onsubmit={saveSmtp}>
      <label><span>{$t('smtp_host')}</span><input bind:value={smtp.smtp_host} autocomplete="off" /></label>
      <label><span>{$t('smtp_port')}</span><input bind:value={smtp.smtp_port} autocomplete="off" /></label>
      <label><span>{$t('smtp_username')}</span><input bind:value={smtp.smtp_username} autocomplete="off" /></label>
      <label><span>{$t('smtp_from')}</span><input bind:value={smtp.smtp_from} autocomplete="off" /></label>
      <label>
        <span>{$t('smtp_password')} {smtp.smtp_password_set ? '✓' : ''}</span>
        <input type="password" bind:value={smtpPassword} placeholder={$t('leave_blank_keep')} autocomplete="new-password" />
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

<style>
  .admin {
    max-width: 50rem;
    margin: 0 auto;
    padding: 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }
  .admin__head {
    display: flex;
    align-items: center;
    gap: 0.75rem;
  }
  .admin__head h2 {
    margin: 0;
  }
  h3 {
    margin: 0.5rem 0 0;
  }
  .grid {
    width: 100%;
    border-collapse: collapse;
  }
  .grid th,
  .grid td {
    padding: 0.4rem 0.5rem;
    border-bottom: 1px solid var(--line, #ddd);
    text-align: left;
    vertical-align: middle;
  }
  .row-actions {
    display: flex;
    gap: 0.4rem;
  }
  .add {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem;
    margin-top: 0.5rem;
  }
  .add .dl {
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
  }
  .error {
    color: var(--danger, #c0392b);
  }
  .smtp {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    max-width: 26rem;
  }
  .smtp label {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }
  .smtp label span {
    font-size: 0.82rem;
    color: var(--muted, #666);
  }
  .smtp__hint {
    font-size: 0.8rem;
  }
  .ok {
    color: var(--ink, inherit);
    font-weight: 600;
  }
  code {
    word-break: break-all;
  }
</style>
