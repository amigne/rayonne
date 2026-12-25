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

{#if loading || done || !valid}
  <div class="login">
    <h1>Rayonne</h1>
    {#if loading}
      <p class="muted">{$t('loading')}</p>
    {:else if done}
      <p class="ok">{$t('account_ready')}</p>
      <button class="primary" onclick={onDone}>{$t('sign_in')}</button>
    {:else}
      <p class="error" role="alert">{$t('invitation_invalid')}</p>
      <button onclick={onDone}>{$t('back')}</button>
    {/if}
  </div>
{:else}
  <form class="login" onsubmit={submit}>
    <h1>Rayonne</h1>
    <p class="tagline">{$t('accept_intro')} <strong>{email}</strong></p>
    <label>
      {$t('your_name')}
      <input bind:value={name} required autocomplete="name" />
    </label>
    <label>
      {$t('password')}
      <input type="password" bind:value={password} required autocomplete="new-password" />
    </label>
    <label>
      {$t('password_confirm')}
      <input type="password" bind:value={confirm} required autocomplete="new-password" />
    </label>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <button type="submit" class="primary" disabled={busy || !name.trim() || !password}>
      {busy ? $t('creating') : $t('create_account')}
    </button>
  </form>
{/if}
