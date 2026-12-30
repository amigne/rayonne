<script lang="ts">
  import { api } from '../lib/api';
  import { explain, t } from '../lib/i18n';

  // The page of a link that an administrator gave to someone who forgot their password.
  let {
    token,
    onDone,
    onBack,
  }: {
    token: string;
    onDone: () => void;
    /** Nothing changed: whoever is signed in here stays so. */
    onBack: () => void;
  } = $props();

  let email = $state<string>();
  let step = $state<'loading' | 'over' | 'choose' | 'done'>('loading');
  let password = $state('');
  let confirm = $state('');
  let busy = $state(false);
  let error = $state('');

  $effect(() => {
    api
      .passwordLink(token)
      .then((link) => {
        email = link.email;
        step = link.valid ? 'choose' : 'over';
      })
      .catch((e) => {
        error = $explain(e);
        step = 'over';
      });
  });

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (busy) return;
    if (password !== confirm) {
      error = $t('passwords_differ');
      return;
    }
    busy = true;
    error = '';
    try {
      await api.choosePassword(token, password);
      step = 'done';
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

{#if step === 'choose'}
  <form class="login" onsubmit={submit}>
    <h1>Rayonne</h1>
    <p class="tagline">{$t('password_choose_for')} <strong>{email}</strong></p>
    <!-- For password managers, which need to know the account. -->
    <input type="email" value={email} autocomplete="username" hidden readonly />
    <label>
      {$t('password_new')}
      <input type="password" bind:value={password} required autocomplete="new-password" />
    </label>
    <label>
      {$t('password_confirm')}
      <input type="password" bind:value={confirm} required autocomplete="new-password" />
    </label>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <button type="submit" class="primary" disabled={busy || !password}>{$t('save')}</button>
  </form>
{:else}
  <div class="login">
    <h1>Rayonne</h1>
    {#if step === 'loading'}
      <p class="muted">{$t('loading')}</p>
    {:else if step === 'done'}
      <p class="ok" role="status">{$t('password_chosen')}</p>
      <button class="primary" onclick={onDone}>{$t('sign_in')}</button>
    {:else}
      <p class="error" role="alert">{error || $t('rejected_link_over')}</p>
      <button onclick={onBack}>{$t('back')}</button>
    {/if}
  </div>
{/if}
