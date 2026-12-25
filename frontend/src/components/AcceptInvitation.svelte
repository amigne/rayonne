<script lang="ts">
  import { api } from '../lib/api';
  import { explain, t } from '../lib/i18n';

  let { token, onDone }: { token: string; onDone: () => void } = $props();

  let loading = $state(true);
  let valid = $state(false);
  let email = $state('');
  let name = $state('');
  let password = $state('');
  let confirm = $state('');
  let busy = $state(false);
  let error = $state('');
  let done = $state(false);

  $effect(() => {
    api
      .getInvitation(token)
      .then((r) => {
        valid = !!r.valid;
        email = r.email ?? '';
      })
      .catch(() => (valid = false))
      .finally(() => (loading = false));
  });

  async function submit(e: Event): Promise<void> {
    e.preventDefault();
    if (busy) return;
    if (password !== confirm) {
      error = $t('passwords_differ');
      return;
    }
    busy = true;
    error = '';
    try {
      await api.acceptInvitation(token, name.trim(), password);
      done = true;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

<div class="auth">
  <div class="card">
    <h1>Rayonne</h1>
    {#if loading}
      <p class="muted">{$t('loading')}</p>
    {:else if done}
      <p class="ok">{$t('account_ready')}</p>
      <button class="primary" onclick={onDone}>{$t('sign_in')}</button>
    {:else if !valid}
      <p class="error">{$t('invitation_invalid')}</p>
      <button onclick={onDone}>{$t('back')}</button>
    {:else}
      <p class="muted">{$t('accept_intro')} <strong>{email}</strong></p>
      <form onsubmit={submit}>
        <label>
          <span>{$t('your_name')}</span>
          <input bind:value={name} required autocomplete="name" />
        </label>
        <label>
          <span>{$t('password')}</span>
          <input type="password" bind:value={password} required autocomplete="new-password" />
        </label>
        <label>
          <span>{$t('password_confirm')}</span>
          <input type="password" bind:value={confirm} required autocomplete="new-password" />
        </label>
        {#if error}<p class="error">{error}</p>{/if}
        <button type="submit" class="primary" disabled={busy || !name.trim() || !password}>
          {busy ? $t('creating') : $t('create_account')}
        </button>
      </form>
    {/if}
  </div>
</div>

<style>
  .auth {
    display: flex;
    justify-content: center;
    padding: var(--space-6) var(--space-4);
  }
  .card {
    width: 100%;
    max-width: 22rem;
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-5);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  .card h1 {
    margin: 0;
    font-size: var(--text-xl);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  label span {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .ok {
    color: var(--ink);
    font-weight: var(--weight-medium);
  }
  .error {
    color: var(--danger);
  }
</style>
