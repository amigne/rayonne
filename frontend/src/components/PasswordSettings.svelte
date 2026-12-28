<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { holdDialog } from '../lib/unsaved.svelte';

  // Changes the password of the person, and ends their other sessions.
  let { email }: { email: string } = $props();

  let open = $state(false);
  let password = $state('');
  let chosen = $state('');
  let confirm = $state('');
  holdDialog(() => !!(password || chosen || confirm) && 'changes');
  let busy = $state(false);
  let status = $state('');
  let error = $state('');

  function toggle(): void {
    open = !open;
    password = chosen = confirm = status = error = '';
  }

  async function run(action: () => Promise<unknown>, done: string): Promise<void> {
    if (busy) return;
    busy = true;
    status = error = '';
    try {
      await action();
      if (open) toggle();
      status = done;
    } catch (e) {
      const tooMany = e instanceof ApiError && e.status === 429;
      error = tooMany ? $t('too_many_attempts') : $explain(e);
    }
    busy = false;
  }

  function submit(e: SubmitEvent): void {
    e.preventDefault();
    if (chosen !== confirm) {
      error = $t('passwords_differ');
      return;
    }
    void run(() => api.changePassword(password, chosen), $t('password_changed'));
  }

  const focus = (el: HTMLElement): void => el.focus();
</script>

<section aria-labelledby="password-settings">
  <h3 id="password-settings">{$t('password_and_sessions')}</h3>
  {#if open}
    <form onsubmit={submit}>
      <p class="muted">{$t('password_change_hint')}</p>
      <input type="email" value={email} autocomplete="username" hidden readonly />
      <label>
        {$t('password_current')}
        <input
          type="password"
          bind:value={password}
          autocomplete="current-password"
          required
          {@attach focus}
        />
      </label>
      <label>
        {$t('password_new')}
        <input type="password" bind:value={chosen} autocomplete="new-password" required />
      </label>
      <label>
        {$t('password_confirm')}
        <input type="password" bind:value={confirm} autocomplete="new-password" required />
      </label>
      <div class="row">
        <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
        <button type="button" onclick={toggle}>{$t('cancel')}</button>
      </div>
    </form>
  {:else}
    <div class="row">
      <button type="button" onclick={toggle}>{$t('password_change')}</button>
      <button
        type="button"
        disabled={busy}
        onclick={() => run(() => api.endOtherSessions(), $t('sessions_ended'))}
      >
        {$t('sessions_end')}
      </button>
    </div>
  {/if}
  <p class="muted" role="status">{status}</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  section {
    margin-top: var(--space-4);
    padding-top: var(--space-4);
    border-top: 1px solid var(--line);
  }
  h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-base);
  }
  form,
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  p {
    margin: 0;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
</style>
