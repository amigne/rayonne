<script lang="ts">
  import { ApiError } from '../lib/api';
  import { hidden, HIDE_KEY } from '../lib/hidden.svelte';
  import { explain, fill, t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  // Asks for the password. It says the same to those who hide nothing.
  let { email, onClose }: { email: string; onClose: () => void } = $props();

  let password = $state('');
  let busy = $state(false);
  let error = $state('');

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (busy) return;
    busy = true;
    error = '';
    try {
      await hidden.show(password);
      onClose();
    } catch (err) {
      const tooMany = err instanceof ApiError && err.status === 429;
      error = tooMany ? $t('too_many_attempts') : $explain(err);
      password = '';
    }
    busy = false;
  }
</script>

<Modal title={$t('hidden_show')} {onClose} {busy}>
  <form onsubmit={submit}>
    <p>{$fill($t('hidden_show_hint'), { minutes: String(hidden.minutes), key: HIDE_KEY })}</p>
    <input type="email" value={email} autocomplete="username" hidden readonly />
    <label>
      {$t('password')}
      <input type="password" bind:value={password} autocomplete="current-password" required />
    </label>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      <button type="button" class="ghost" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
      <button type="submit" class="primary" disabled={busy}>{$t('hidden_show_do')}</button>
    </div>
  </form>
</Modal>

<style>
  form,
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  p {
    margin: 0;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
