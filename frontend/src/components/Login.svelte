<script lang="ts">
  import { api, ApiError, setToken, type User } from '../lib/api';
  import { explain, t } from '../lib/i18n';

  let { onLogin }: { onLogin: (u: User) => void } = $props();

  let mode = $state<'login' | 'register'>('login');

  // --- Connexion ---
  let email = $state('');
  let password = $state('');
  let totp = $state('');
  let needTotp = $state(false);
  let lostApp = $state(false);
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
      const refused = needTotp && err instanceof ApiError && err.status === 401;
      if (refused) error = $t('rejected_wrong_code');
      else error = $explain(err);
    }
    busy = false;
  }

  // --- Inscription libre (si ouverte) ---
  let reg = $state<{ open: boolean; captcha_enabled: boolean; captcha_site_key: string | null }>({
    open: false,
    captcha_enabled: false,
    captcha_site_key: null,
  });
  let regEmail = $state('');
  let regName = $state('');
  let regPassword = $state('');
  let captchaToken = $state('');
  let regDone = $state(false);
  let captchaEl = $state<HTMLDivElement>();
  let captchaWidget: string | undefined;

  $effect(() => {
    api
      .registrationStatus()
      .then(
        (r) =>
          (reg = {
            open: !!r.open,
            captcha_enabled: !!r.captcha_enabled,
            captcha_site_key: r.captcha_site_key ?? null,
          }),
      )
      .catch(() => {});
  });

  // Loads and shows the captcha (Turnstile) when it is needed.
  $effect(() => {
    if (mode !== 'register' || !reg.captcha_enabled || !reg.captcha_site_key || !captchaEl) return;
    const ts = () => window.turnstile;
    const render = (): void => {
      if (!captchaEl) return;
      if (captchaWidget) ts()?.remove(captchaWidget);
      captchaWidget = ts()?.render(captchaEl, {
        sitekey: reg.captcha_site_key,
        callback: (token: string) => (captchaToken = token),
        'expired-callback': () => (captchaToken = ''),
      });
    };
    if (ts()) {
      render();
    } else if (!document.getElementById('cf-turnstile')) {
      const s = document.createElement('script');
      s.id = 'cf-turnstile';
      s.src = 'https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit';
      s.async = true;
      s.onload = render;
      s.onerror = () => {
        // To try again when the form is shown again.
        s.remove();
        error = $t('captcha_unreachable');
      };
      document.head.appendChild(s);
    } else {
      const timer = setInterval(() => {
        if (ts()) {
          clearInterval(timer);
          render();
        }
      }, 200);
      return () => clearInterval(timer);
    }
  });

  async function registerSubmit(e: Event): Promise<void> {
    e.preventDefault();
    error = '';
    if (reg.captcha_enabled && !captchaToken) {
      error = $t('captcha_required');
      return;
    }
    busy = true;
    try {
      await api.register({
        email: regEmail.trim(),
        name: regName.trim(),
        password: regPassword,
        captcha_token: captchaToken || undefined,
      });
      regDone = true;
    } catch (err) {
      // A captcha is only valid once: ask for a new one before the next try.
      captchaToken = '';
      if (captchaWidget) window.turnstile?.reset(captchaWidget);
      error = $explain(err);
    }
    busy = false;
  }

  function backToLogin(): void {
    mode = 'login';
    regDone = false;
    error = '';
    email = regEmail;
  }
</script>

{#if mode === 'login'}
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
      <p class="hint">{lostApp ? $t('recovery_code_prompt') : $t('totp_prompt')}</p>
      <label>
        {lostApp ? $t('recovery_code') : $t('totp_code')}
        <input
          inputmode={lostApp ? 'text' : 'numeric'}
          bind:value={totp}
          required
          autocapitalize="off"
          spellcheck="false"
          autocomplete={lostApp ? 'off' : 'one-time-code'}
        />
      </label>
      <p class="switch">
        <button
          type="button"
          class="link"
          onclick={() => {
            lostApp = !lostApp;
            totp = '';
            error = '';
          }}
        >
          {lostApp ? $t('use_app') : $t('use_recovery_code')}
        </button>
      </p>
    {/if}

    {#if error}<p class="error" role="alert">{error}</p>{/if}

    <button type="submit" class="primary" disabled={busy}>
      {busy ? $t('signing_in') : $t('sign_in')}
    </button>

    {#if reg.open}
      <p class="switch">
        {$t('no_account')}
        <button
          type="button"
          class="link"
          onclick={() => {
            mode = 'register';
            error = '';
          }}
        >
          {$t('create_account')}
        </button>
      </p>
    {/if}
  </form>
{:else if regDone}
  <div class="login done">
    <h1>Rayonne</h1>
    <p class="ok">{$t('account_ready')}</p>
    <button class="primary" onclick={backToLogin}>{$t('sign_in')}</button>
  </div>
{:else}
  <form class="login" onsubmit={registerSubmit}>
    <h1>Rayonne</h1>
    <p class="tagline">{$t('register_intro')}</p>

    <label>
      {$t('email')}
      <input type="email" bind:value={regEmail} required autocomplete="username" />
    </label>
    <label>
      {$t('your_name')}
      <input bind:value={regName} required autocomplete="name" />
    </label>
    <label>
      {$t('password')}
      <input type="password" bind:value={regPassword} required autocomplete="new-password" />
    </label>

    {#if reg.captcha_enabled && reg.captcha_site_key}
      <div class="captcha" bind:this={captchaEl}></div>
    {/if}

    {#if error}<p class="error" role="alert">{error}</p>{/if}

    <button type="submit" class="primary" disabled={busy}>
      {busy ? $t('creating') : $t('create_account')}
    </button>
    <p class="switch">
      <button
        type="button"
        class="link"
        onclick={() => {
          mode = 'login';
          error = '';
        }}
      >
        ← {$t('sign_in')}
      </button>
    </p>
  </form>
{/if}

<style>
  .switch {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .link {
    padding: 0;
    border: none;
    background: none;
    color: var(--accent);
    text-decoration: underline;
    cursor: pointer;
    font: inherit;
  }
  .captcha {
    min-height: 1rem;
  }
</style>
