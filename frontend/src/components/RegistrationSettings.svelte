<script lang="ts">
  import { api, type Registration } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';
  import SecretField from './SecretField.svelte';

  let loaded = $state(false);
  let open = $state(false);
  let captcha = $state(false);
  let siteKey = $state('');
  let secret = $state('');
  let secretSet = $state(false);
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  /** What the server had: only what is changed here is sent, for someone else's changes to stay. */
  let before = { mode: '', captcha_enabled: false, captcha_site_key: '' };
  const draft = follow(() => [open, captcha, siteKey, secret]);

  function show(s: Registration): void {
    open = s.registration_mode === 'open';
    captcha = s.captcha_enabled;
    siteKey = s.captcha_site_key ?? '';
    secretSet = s.captcha_secret_set;
    secret = '';
    before = current();
    loaded = true;
    draft.saved();
  }

  const current = (): typeof before => ({
    mode: open ? 'open' : 'locked',
    captcha_enabled: captcha,
    captcha_site_key: siteKey,
  });

  function fail(e: unknown): void {
    error = $explain(e);
  }

  $effect(() => {
    api.adminGetRegistration().then(show).catch(fail);
  });

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    busy = true;
    saved = false;
    error = '';
    try {
      const changed = Object.entries(current()).filter(
        ([name, value]) => before[name as keyof typeof before] !== value,
      );
      const change: Record<string, string | boolean> = Object.fromEntries(changed);
      if (secret) change.captcha_secret = secret;
      show(await api.adminSetRegistration(change));
      saved = true;
    } catch (err) {
      fail(err);
    }
    busy = false;
  }
</script>

<h3>{$t('registration')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if loaded}
  <form onsubmit={save} oninput={() => (saved = false)}>
    <label class="check">
      <input type="checkbox" bind:checked={open} />
      {$t('registration_open')}
    </label>
    <p class="muted">{$t(open ? 'registration_open_hint' : 'registration_locked_hint')}</p>
    <label class="check">
      <input type="checkbox" bind:checked={captcha} />
      {$t('captcha_enable')}
    </label>
    {#if captcha}
      <p class="muted">{$t('captcha_hint')}</p>
      <label>
        <span>{$t('captcha_site_key')}</span>
        <input bind:value={siteKey} required autocomplete="off" />
      </label>
      <SecretField label={$t('captcha_secret')} saved={secretSet} bind:value={secret} required />
    {:else if open}
      <p class="warning">{$t('captcha_missing')}</p>
    {/if}
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      <span role="status">{saved ? $t('saved') : ''}</span>
    </div>
  </form>
{/if}

<style>
  h3 {
    margin: var(--space-2) 0 0;
  }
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
  .check {
    flex-direction: row;
    align-items: center;
    gap: var(--space-2);
  }
  p {
    margin: 0;
  }
  label span,
  .muted,
  .warning {
    font-size: var(--text-sm);
  }
  label span,
  .muted {
    color: var(--muted);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .error,
  .warning {
    color: var(--danger);
  }
</style>
