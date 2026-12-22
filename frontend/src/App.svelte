<script lang="ts">
  import { api, getToken, setToken, type User } from './lib/api';
  import { t, locale, setLocale } from './lib/i18n';
  import { theme, setTheme } from './lib/theme';
  import Login from './components/Login.svelte';
  import Browse from './components/Browse.svelte';
  import Detail from './components/Detail.svelte';
  import Reader from './components/Reader.svelte';
  import Footer from './components/Footer.svelte';

  let user = $state<User | null>(null);
  let ready = $state(false);

  type View =
    | { name: 'browse' }
    | { name: 'detail'; bookId: string }
    | { name: 'reader'; bookId: string; format: string };

  let view = $state<View>({ name: 'browse' });

  $effect(() => {
    if (getToken()) {
      api
        .me()
        .then((u) => (user = u))
        .catch(() => setToken(null))
        .finally(() => (ready = true));
    } else {
      ready = true;
    }
  });

  function onLogin(u: User): void {
    user = u;
    view = { name: 'browse' };
  }

  async function logout(): Promise<void> {
    try {
      await api.logout();
    } catch {
      /* session déjà invalide */
    }
    setToken(null);
    user = null;
  }
</script>

<div class="app">
  <header class="appbar">
    <button class="brand" onclick={() => (view = { name: 'browse' })}>Rayonne</button>
    <div class="spacer"></div>
    <nav class="theme" aria-label={$t('theme')}>
      <button
        class={$theme === 'light' ? 'active' : ''}
        onclick={() => setTheme('light')}
        title={$t('theme_light')}
        aria-label={$t('theme_light')}
        aria-pressed={$theme === 'light'}>☀</button>
      <button
        class={$theme === 'dark' ? 'active' : ''}
        onclick={() => setTheme('dark')}
        title={$t('theme_dark')}
        aria-label={$t('theme_dark')}
        aria-pressed={$theme === 'dark'}>☾</button>
      <button
        class={$theme === 'system' ? 'active' : ''}
        onclick={() => setTheme('system')}
        title={$t('theme_system')}
        aria-label={$t('theme_system')}
        aria-pressed={$theme === 'system'}>⌂</button>
    </nav>
    <nav class="lang">
      <button class={$locale === 'fr' ? 'active' : ''} onclick={() => setLocale('fr')}>FR</button>
      <button class={$locale === 'en' ? 'active' : ''} onclick={() => setLocale('en')}>EN</button>
    </nav>
    {#if user}
      <span class="who">{user.email}</span>
      <button onclick={logout}>{$t('sign_out')}</button>
    {/if}
  </header>

  <main class="content">
    {#if !ready}
      <p class="muted">{$t('loading')}</p>
    {:else if !user}
      <Login {onLogin} />
    {:else if view.name === 'browse'}
      <Browse onOpen={(id) => (view = { name: 'detail', bookId: id })} />
    {:else if view.name === 'detail'}
      <Detail
        bookId={view.bookId}
        onRead={(id, format) => (view = { name: 'reader', bookId: id, format })}
        onBack={() => (view = { name: 'browse' })}
        onOpen={(id) => (view = { name: 'detail', bookId: id })}
      />
    {:else if view.name === 'reader'}
      <Reader
        bookId={view.bookId}
        format={view.format}
        onBack={() => (view = { name: 'detail', bookId: (view as { bookId: string }).bookId })}
      />
    {/if}
  </main>

  <Footer />
</div>
