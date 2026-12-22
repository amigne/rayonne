<script lang="ts">
  import { api, setToken, type User } from '../lib/api';
  import { t } from '../lib/i18n';

  let { onLogin }: { onLogin: (u: User) => void } = $props();

  let email = $state('');
  let password = $state('');
  let totp = $state('');
  let needTotp = $state(false);
  let error = $state('');
  let busy = $state(false);

  async function submit(e: Event): Promise<void> {
    e.preventDefault();
    error = '';
    busy = true;
    try {
      const res = await api.login(email, password, needTotp ? totp : undefined);
      if (res.totp_required) {
        needTotp = true;
        busy = false;
        return;
      }
      setToken(res.token);
      onLogin(await api.me());
    } catch (err) {
      error = err instanceof Error ? err.message : 'erreur';
    }
    busy = false;
  }
</script>

<form class="login" onsubmit={submit}>
  <h1>Rayonne</h1>
  <p class="tagline">{$t('tagline')}</p>

  <label>
    {$t('email')}
    <input type="email" bind:value={email} required autocomplete="username" />
  </label>
  <label>
    {$t('password')}
    <input type="password" bind:value={password} required autocomplete="current-password" />
  </label>

  {#if needTotp}
    <p class="hint">{$t('totp_prompt')}</p>
    <label>
      {$t('totp_code')}
      <input inputmode="numeric" bind:value={totp} autocomplete="one-time-code" />
    </label>
  {/if}

  {#if error}<p class="error">{error}</p>{/if}

  <button type="submit" disabled={busy}>{busy ? $t('signing_in') : $t('sign_in')}</button>
</form>
