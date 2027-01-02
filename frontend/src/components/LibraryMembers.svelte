<script lang="ts">
  import { api, type Role } from '../lib/api';
  import { refocus } from '../lib/focus';
  import { explain, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { follow } from '../lib/unsaved.svelte';

  let {
    libraryId,
    busy = $bindable(false),
    onChanged = () => {},
  }: {
    libraryId: string;
    /** A change is under way: what is around stays, to tell how that ends. */
    busy?: boolean;
    onChanged?: () => void;
  } = $props();

  type Member = { id: string; email: string; role: Role; can_download: boolean; active: boolean };

  let members = $state<Member[] | null>(null);
  let confirming = $state('');
  let panel = $state<HTMLElement>();
  let error = $state('');
  const here = presence();

  let email = $state('');
  let role = $state<Role>('read');
  let canDownload = $state(false);
  const draft = follow(() => email);
  draft.saved();

  const roles: Role[] = ['read', 'read_write', 'admin'];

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
    error = $explain(e);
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
      if (here.gone) tellLate($t('share_library'), error);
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
      draft.saved();
      await load(libraryId);
    });
  }

  function save(m: Member): Promise<void> {
    return run(() => api.shareLibrary(libraryId, m.id, m.role, m.can_download));
  }

  function askRemove(id: string): void {
    confirming = id;
    void refocus(panel, `[data-member="${id}"] button`);
  }
  function keep(id: string): void {
    confirming = '';
    void refocus(panel, `[data-member="${id}"] .ask`);
  }
  async function remove(m: Member): Promise<void> {
    const at = members?.indexOf(m) ?? 0;
    await run(async () => {
      await api.removeMember(libraryId, m.id);
      confirming = '';
      members = (members ?? []).filter((other) => other.id !== m.id);
    });
    const near = confirming || members?.[Math.min(at, members.length - 1)]?.id;
    void refocus(panel, `[data-member="${near}"] button`);
  }
</script>

{#snippet roleOptions()}
  {#each roles as r (r)}<option value={r}>{$t(`role_${r}`)}</option>{/each}
{/snippet}

<div class="members" bind:this={panel} tabindex="-1">
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if members}
    <ul>
      {#each members as m (m.id)}
        <li data-member={m.id}>
          <span class="email">
            {m.email}
            {#if !m.active}<span class="muted">({$t('account_off')})</span>{/if}
          </span>
          {#if confirming === m.id}
            <span class="error">{$t('remove_access_confirm')}</span>
            <button class="ghost" disabled={busy} onclick={() => keep(m.id)}>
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
            <button class="ghost ask" disabled={busy} onclick={() => askRemove(m.id)}>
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
      <input type="email" bind:value={email} required autocomplete="off" />
    </label>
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
    outline: none;
  }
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
</style>
