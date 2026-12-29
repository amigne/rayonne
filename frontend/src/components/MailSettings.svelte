<script lang="ts">
  import { api } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';
  import SecretField from './SecretField.svelte';

  let form = $state({ smtp_host: '', smtp_port: '', smtp_username: '', smtp_from: '' });
  let password = $state('');
  let passwordSet = $state(false);
  let loaded = $state(false);
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => [form, password]);

  function show(s: Awaited<ReturnType<typeof api.adminGetSmtp>>): void {
    form = {
      smtp_host: s.smtp_host ?? '',
      smtp_port: s.smtp_port ?? '',
      smtp_username: s.smtp_username ?? '',
      smtp_from: s.smtp_from ?? '',
    };
    password = '';
    passwordSet = !!s.smtp_password_set;
    loaded = true;
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetSmtp()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  async function run(request: () => Promise<void>): Promise<void> {
    busy = true;
    saved = false;
    error = '';
    try {
      await request();
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }

  function save(e: Event): void {
    e.preventDefault();
    void run(async () => {
      show(await api.adminSetSmtp({ ...form, ...(password && { smtp_password: password }) }));
      saved = true;
    });
  }

  /** What is typed stays. */
  function removePassword(): void {
    void run(async () => {
      passwordSet = (await api.adminSetSmtp({ smtp_password: '' })).smtp_password_set;
    });
  }
</script>

<h3>{$t('smtp_settings')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if loaded}
  <form onsubmit={save} oninput={() => (saved = false)}>
    <label>
      <span>{$t('smtp_host')}</span><input bind:value={form.smtp_host} autocomplete="off" />
    </label>
    <label>
      <span>{$t('smtp_port')}</span><input bind:value={form.smtp_port} autocomplete="off" />
    </label>
    <label>
      <span>{$t('smtp_username')}</span>
      <input bind:value={form.smtp_username} autocomplete="off" />
    </label>
    <label>
      <span>{$t('smtp_from')}</span><input bind:value={form.smtp_from} autocomplete="off" />
    </label>
    <SecretField label={$t('smtp_password')} saved={passwordSet} bind:value={password} />
    <p class="muted">{$t('smtp_hint')}</p>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      {#if passwordSet}
        <button type="button" class="ghost" onclick={removePassword} disabled={busy}>
          {$t('smtp_remove_password')}
        </button>
      {/if}
      <span role="status">{saved ? $t('saved') : ''}</span>
    </div>
  </form>
{/if}

<style>
  form,
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-width: 26rem;
  }
  label {
    gap: var(--space-1);
  }
  label span,
  .muted {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
</style>
