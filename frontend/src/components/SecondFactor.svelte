<script lang="ts">
  import { api, ApiError, type SecondFactorSetup } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { holdDialog } from '../lib/unsaved.svelte';
  import CopyButton from './CopyButton.svelte';

  type Step = 'idle' | 'enable' | 'scan' | 'codes' | 'renew' | 'disable';

  let step = $state<Step>('idle');
  let enabled = $state<boolean | null>(null);
  let codesLeft = $state(0);
  let setup = $state<SecondFactorSetup | null>(null);
  let codes = $state<string[]>([]);
  /** The codes on screen are kept elsewhere. */
  let kept = $state(false);
  holdDialog(() => codes.length > 0 && !kept && 'secret');
  let password = $state('');
  let code = $state('');
  let busy = $state(false);
  let error = $state('');

  async function load(): Promise<void> {
    try {
      const state = await api.secondFactor();
      enabled = state.enabled;
      codesLeft = state.recovery_codes;
    } catch (e) {
      error = $explain(e);
    }
  }

  $effect(() => {
    load();
  });

  function go(next: Step): void {
    step = next;
    password = '';
    code = '';
    error = '';
    if (next === 'idle') {
      setup = null;
      codes = [];
    }
  }

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = '';
    try {
      if (step === 'enable') {
        const ready = await api.setUpSecondFactor(password);
        go('scan');
        setup = ready;
      } else if (step === 'disable') {
        await api.disableSecondFactor(password);
        go('idle');
      } else {
        const r = await (step === 'scan'
          ? api.verifySecondFactor(code)
          : api.renewRecoveryCodes(password));
        go('codes');
        kept = false;
        codes = r.recovery_codes;
      }
      await load();
    } catch (err) {
      const tooMany = err instanceof ApiError && err.status === 429;
      error = tooMany ? $t('too_many_attempts') : $explain(err);
    }
    busy = false;
  }

  function saveCodes(): void {
    const text = `${$t('recovery_codes')} - Rayonne (${location.host})\n\n${codes.join('\n')}\n`;
    const link = document.createElement('a');
    link.href = URL.createObjectURL(new Blob([text], { type: 'text/plain' }));
    link.download = `rayonne-${$t('recovery_codes_file')}.txt`;
    link.click();
    kept = true;
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  }

  /** The key in groups of four letters, to type it by hand. */
  const grouped = (secret: string): string => secret.match(/.{1,4}/g)?.join(' ') ?? secret;
  const focus = (el: HTMLElement): void => el.focus();
</script>

<section aria-labelledby="second-factor">
  <h3 id="second-factor">{$t('second_factor')}</h3>

  {#if step === 'idle'}
    {#if enabled === false}
      <p class="muted">{$t('second_factor_hint')}</p>
      <button type="button" onclick={() => go('enable')}>{$t('second_factor_enable')}</button>
    {:else if enabled}
      <p>{$t('second_factor_on')}</p>
      <p class={codesLeft < 3 ? 'error' : 'muted'}>{$t('recovery_codes_left')} {codesLeft}</p>
      <div class="row">
        <button type="button" onclick={() => go('renew')}>{$t('recovery_codes_renew')}</button>
        <button type="button" onclick={() => go('disable')}>{$t('second_factor_disable')}</button>
      </div>
    {/if}
  {:else if step === 'codes'}
    <p role="status">{$t('recovery_codes_hint')}</p>
    <ul class="codes">
      {#each codes as c (c)}<li><code>{c}</code></li>{/each}
    </ul>
    <div class="row">
      <button type="button" onclick={saveCodes}>{$t('recovery_codes_download')}</button>
      <CopyButton text={codes.join('\n')} onCopied={() => (kept = true)} />
      <button type="button" class="primary" onclick={() => go('idle')}>
        {$t('recovery_codes_kept')}
      </button>
    </div>
  {:else}
    <form onsubmit={submit}>
      {#if step === 'scan' && setup}
        <p>{$t('second_factor_scan')}</p>
        <img
          src={`data:image/svg+xml,${encodeURIComponent(setup.qr_svg)}`}
          alt={$t('second_factor_qr')}
        />
        <p class="muted">
          {$t('second_factor_key')}<br />
          <code class="key">{grouped(setup.secret)}</code>
        </p>
        <label>
          {$t('second_factor_first_code')}
          <input
            bind:value={code}
            inputmode="numeric"
            autocomplete="one-time-code"
            required
            {@attach focus}
          />
        </label>
      {:else}
        {#if step === 'disable'}<p>{$t('second_factor_disable_hint')}</p>{/if}
        {#if step === 'renew'}<p>{$t('recovery_codes_renew_hint')}</p>{/if}
        <label>
          {$t('confirm_password')}
          <input
            type="password"
            bind:value={password}
            autocomplete="current-password"
            required
            {@attach focus}
          />
        </label>
      {/if}
      <div class="row">
        <button type="submit" class="primary" disabled={busy}>
          {step === 'disable' ? $t('second_factor_disable') : $t('continue')}
        </button>
        <button type="button" onclick={() => go('idle')}>{$t('cancel')}</button>
      </div>
    </form>
  {/if}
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
    margin: 0 0 var(--space-2);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  img {
    width: 12rem;
    align-self: center;
  }
  .key {
    overflow-wrap: anywhere;
    user-select: all;
  }
  .codes {
    columns: 2;
    margin: 0 0 var(--space-3);
    padding: 0;
    list-style: none;
  }
</style>
