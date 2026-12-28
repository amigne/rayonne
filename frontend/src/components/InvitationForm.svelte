<script lang="ts">
  import { api, type Role } from '../lib/api';
  import type { Library } from '../lib/browse.svelte';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';

  const empty = () => ({
    email: '',
    admin: false,
    library: '',
    role: 'read' as Role,
    download: false,
  });

  let libraries = $state<Library[]>([]);
  let form = $state(empty());
  let busy = $state(false);
  let link = $state('');
  let told = $state('');
  let error = $state('');
  const draft = follow(() => form);
  draft.saved();

  $effect(() => {
    api
      .libraries()
      .then((r) => (libraries = r.libraries.filter((library) => library.role === 'admin')))
      .catch((e) => (error = $explain(e)));
  });

  async function send(e: Event): Promise<void> {
    e.preventDefault();
    if (busy || !form.email.trim()) return;
    busy = true;
    error = '';
    link = '';
    try {
      const sent = await api.createInvitation({
        email: form.email.trim(),
        is_global_admin: form.admin,
        library_id: form.library || undefined,
        role: form.library ? form.role : undefined,
        can_download: form.download,
      });
      link = sent.accept_url ?? '';
      told = sent.email_failed
        ? 'invite_failed'
        : sent.email_sent
          ? 'invite_sent'
          : 'invite_not_sent';
      form = empty();
      draft.saved();
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

<h3>{$t('invitations')}</h3>
<form onsubmit={send}>
  <input
    type="email"
    bind:value={form.email}
    placeholder={$t('account_email')}
    aria-label={$t('account_email')}
    required
    autocomplete="off"
  />
  <label>
    <input type="checkbox" bind:checked={form.admin} />
    {$t('global_admin')}
  </label>
  <select bind:value={form.library} aria-label={$t('libraries')}>
    <option value="">{$t('no_library')}</option>
    {#each libraries as library (library.id)}
      <option value={library.id}>{library.name}</option>
    {/each}
  </select>
  {#if form.library}
    <select bind:value={form.role} aria-label={$t('role')}>
      <option value="read">{$t('role_read')}</option>
      <option value="read_write">{$t('role_read_write')}</option>
      <option value="admin">{$t('role_admin')}</option>
    </select>
    <label>
      <input type="checkbox" bind:checked={form.download} />
      {$t('can_download')}
    </label>
  {/if}
  <button type="submit" class="primary" disabled={busy || !form.email.trim()}>
    {$t('send_invite')}
  </button>
</form>
<p class="muted">{$t('invite_libraries_hint')}</p>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if link}
  <p class="muted" role="status">
    {$t(told)} <code>{link}</code>
  </p>
{/if}

<style>
  form {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2) var(--space-3);
  }
  input[type='email'] {
    flex: 1 1 14rem;
    min-width: 0;
    max-width: 26rem;
  }
  label {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
  }
  code {
    word-break: break-all;
  }
</style>
