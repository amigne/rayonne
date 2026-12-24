<script lang="ts">
  import { api, getToken, setToken, type User } from './lib/api';
  import { t } from './lib/i18n';
  import { theme, setTheme } from './lib/theme';
  import { forgetBrowsing } from './lib/browse.svelte';
  import type { Passage } from './lib/search';
  import Login from './components/Login.svelte';
  import Browse from './components/Browse.svelte';
  import Detail from './components/Detail.svelte';
  import Reader from './components/Reader.svelte';
  import Footer from './components/Footer.svelte';
  import AccountMenu from './components/AccountMenu.svelte';
  import PreferencesDialog from './components/PreferencesDialog.svelte';
  import AdminView from './components/AdminView.svelte';
  import AcceptInvitation from './components/AcceptInvitation.svelte';

  let user = $state<User | null>(null);
  let ready = $state(false);
  let prefsOpen = $state(false);

  // Lien d'invitation : ?invite=<jeton> ouvre la page publique d'acceptation.
  let inviteToken = $state(new URLSearchParams(window.location.search).get('invite') ?? '');
  function clearInvite(): void {
    inviteToken = '';
    const url = new URL(window.location.href);
    url.searchParams.delete('invite');
    window.history.replaceState({}, '', url);
  }

  type View =
    | { name: 'browse' }
    | { name: 'detail'; bookId: string }
    // With `passage`, comes from the search and goes back to it.
    | { name: 'reader'; bookId: string; format: string; passage?: Passage }
    | { name: 'admin' };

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
    forgetBrowsing();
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
    {#if user}
      {#if user.is_global_admin}
        <button
          class={view.name === 'admin' ? 'active' : ''}
          onclick={() => (view = { name: 'admin' })}>{$t('admin')}</button>
      {/if}
      <AccountMenu {user} onLogout={logout} onPreferences={() => (prefsOpen = true)} />
    {/if}
  </header>

  {#if prefsOpen && user}
    <PreferencesDialog {user} onUser={(u) => (user = u)} onClose={() => (prefsOpen = false)} />
  {/if}

  <main class="content">
    {#if !ready}
      <p class="muted">{$t('loading')}</p>
    {:else if inviteToken && !user}
      <AcceptInvitation token={inviteToken} onDone={clearInvite} />
    {:else if !user}
      <Login {onLogin} />
    {:else if view.name === 'browse'}
      <Browse
        onOpen={(id) => (view = { name: 'detail', bookId: id })}
        onRead={(id, passage) =>
          (view = { name: 'reader', bookId: id, format: passage.format, passage })}
      />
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
        passage={view.passage}
        onBack={() => {
          if (view.name !== 'reader') return;
          view = view.passage ? { name: 'browse' } : { name: 'detail', bookId: view.bookId };
        }}
      />
    {:else if view.name === 'admin'}
      <AdminView {user} onBack={() => (view = { name: 'browse' })} />
    {/if}
  </main>

  <Footer />
</div>
