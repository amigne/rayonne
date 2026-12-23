<script lang="ts">
  import { api, type User } from '../lib/api';
  import { t } from '../lib/i18n';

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

  $effect(() => {
    loadUsers();
    loadLibs();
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
</style>
