<script lang="ts">
  import { api, type Role } from '../lib/api';
  import { t } from '../lib/i18n';

  let {
    libraryId,
    suggestions = [],
    onChanged = () => {},
  }: {
    libraryId: string;
    // Email addresses to offer, for those allowed to list the accounts.
    suggestions?: string[];
    onChanged?: () => void;
  } = $props();

  type Member = { id: string; email: string; role: Role; can_download: boolean };

  let members = $state<Member[] | null>(null);
  let confirming = $state('');
  let busy = $state(false);
  let error = $state('');

  let email = $state('');
  let role = $state<Role>('read');
  let canDownload = $state(false);

  const roles: Role[] = ['read', 'read_write', 'admin'];
  const uid = $props.id();
  const candidates = $derived(suggestions.filter((s) => !members?.some((m) => m.email === s)));

  $effect(() => {
    members = null;
    error = '';
    load(libraryId);
  });

  async function load(library: string): Promise<void> {
    try {
      const r = await api.members(library);
      // Another library may have been selected in the meantime.
      if (library === libraryId) members = r.members;
    } catch (e) {
      if (library === libraryId) fail(e);
    }
  }

  function fail(e: unknown): void {
    error = e instanceof Error ? e.message : $t('error_generic');
  }

  async function run(action: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await action();
      onChanged();
    } catch (e) {
      fail(e);
      // Show again what the server kept.
      await load(libraryId);
    }
    busy = false;
  }

  function add(e: Event): Promise<void> {
    e.preventDefault();
    return run(async () => {
      await api.addMember(libraryId, email.trim(), role, canDownload);
      email = '';
      role = 'read';
      canDownload = false;
      await load(libraryId);
    });
  }

  function save(m: Member): Promise<void> {
    return run(() => api.shareLibrary(libraryId, m.id, m.role, m.can_download));
  }

  function remove(m: Member): Promise<void> {
    return run(async () => {
      await api.removeMember(libraryId, m.id);
      confirming = '';
      members = (members ?? []).filter((other) => other.id !== m.id);
    });
  }
</script>

{#snippet roleOptions()}
  {#each roles as r (r)}<option value={r}>{$t(`role_${r}`)}</option>{/each}
{/snippet}

<div class="members">
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if members}
    <ul>
      {#each members as m (m.id)}
        <li>
          <span class="email">{m.email}</span>
          {#if confirming === m.id}
            <span class="error">{$t('remove_access_confirm')}</span>
            <button class="ghost" disabled={busy} onclick={() => (confirming = '')}>
              {$t('cancel')}
            </button>
            <button class="danger" disabled={busy} onclick={() => remove(m)}>
              {$t('remove_access')}
            </button>
          {:else}
            <select
              bind:value={m.role}
              disabled={busy}
              onchange={() => save(m)}
              aria-label={`${$t('role')} – ${m.email}`}
            >
              {@render roleOptions()}
            </select>
            <label>
              <input
                type="checkbox"
                bind:checked={m.can_download}
                disabled={busy}
                onchange={() => save(m)}
              />
              {$t('can_download')}
            </label>
            <button class="ghost" disabled={busy} onclick={() => (confirming = m.id)}>
              {$t('remove_access')}…
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {:else if !error}
    <p class="muted">{$t('loading')}</p>
  {/if}

  <form onsubmit={add}>
    <label class="field">
      <span>{$t('account_email')}</span>
      <input
        type="email"
        bind:value={email}
        required
        autocomplete="off"
        list={candidates.length ? `${uid}-accounts` : undefined}
      />
    </label>
    {#if candidates.length}
      <datalist id="{uid}-accounts">
        {#each candidates as c (c)}<option value={c}></option>{/each}
      </datalist>
    {/if}
    <label class="field">
      <span>{$t('role')}</span>
      <select bind:value={role}>{@render roleOptions()}</select>
    </label>
    <label><input type="checkbox" bind:checked={canDownload} /> {$t('can_download')}</label>
    <button type="submit" class="primary" disabled={busy || !email.trim()}>
      {$t('add_member')}
    </button>
  </form>
  <p class="muted hint">{$t('share_hint')}</p>
</div>

<style>
  .members {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li,
  form {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }
  li {
    padding: var(--space-2) 0;
    border-bottom: 1px solid var(--line);
  }
  form {
    align-items: flex-end;
  }
  .email {
    flex: 1 1 12rem;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  form > label:not(.field),
  form > button {
    min-height: 2.4rem;
  }
  .field {
    flex-direction: column;
    align-items: stretch;
  }
  .field:first-child {
    flex: 1 1 14rem;
  }
  .field span,
  .hint {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  p {
    margin: 0;
  }
  .error {
    color: var(--danger);
  }
  .danger {
    border-color: var(--danger);
    background: var(--danger);
    color: var(--accent-ink);
  }
</style>
