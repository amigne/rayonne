<script lang="ts">
  import { api, getToken, setToken, type User } from './lib/api';
  import { t } from './lib/i18n';
  import { forgetBrowsing } from './lib/browse.svelte';
  import type { Passage } from './lib/search';
  import Login from './components/Login.svelte';
  import Browse from './components/Browse.svelte';
  import Detail from './components/Detail.svelte';
  import Reader from './components/Reader.svelte';
  import Footer from './components/Footer.svelte';
  import ThemeToggle from './components/ThemeToggle.svelte';
  import AccountMenu from './components/AccountMenu.svelte';
  import PreferencesDialog from './components/PreferencesDialog.svelte';
  import AdminView from './components/AdminView.svelte';
  import AcceptInvitation from './components/AcceptInvitation.svelte';

  let user = $state<User | null>(null);
  let ready = $state(false);
  let prefsOpen = $state(false);
  /** The book shown in the right-side drawer, over the browse grid. */
  let drawerBook = $state<string | null>(null);
  let browseView = $state<Browse>();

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
    drawerBook = null;
    forgetBrowsing();
  }
</script>

{#if ready && user && view.name === 'browse'}
  <!-- La vue principale occupe tout l'écran avec son shell (barre latérale + top bar). -->
  <Browse
    bind:this={browseView}
    {user}
    isAdmin={user.is_global_admin}
    onAdmin={() => (view = { name: 'admin' })}
    onLogout={logout}
    onPreferences={() => (prefsOpen = true)}
    onOpen={(id) => (drawerBook = id)}
    onRead={(id, passage) =>
      (view = { name: 'reader', bookId: id, format: passage.format, passage })}
  />
  {#if drawerBook}
    <!-- La fiche livre s'ouvre en tiroir latéral, par-dessus la grille. -->
    <Detail
      bookId={drawerBook}
      onRead={(id, format) => {
        drawerBook = null;
        view = { name: 'reader', bookId: id, format };
      }}
      onClose={() => (drawerBook = null)}
      onChanged={() => void browseView?.refresh()}
      onOpen={(id) => (drawerBook = id)}
    />
  {/if}
{:else}
  <div class="app">
    <header class="appbar">
      <button class="brand" onclick={() => (view = { name: 'browse' })} aria-label="Rayonne">
        <span class="brand__mark" aria-hidden="true">R</span>
        <span class="brand__name">Rayonne</span>
      </button>
      <div class="spacer"></div>
      <ThemeToggle />
      {#if user}
        {#if user.is_global_admin}
          <button
            class={view.name === 'admin' ? 'active' : ''}
            onclick={() => (view = { name: 'admin' })}>{$t('admin')}</button>
        {/if}
        <AccountMenu {user} onLogout={logout} onPreferences={() => (prefsOpen = true)} />
      {/if}
    </header>

    <main class="content">
      {#if !ready}
        <p class="muted">{$t('loading')}</p>
      {:else if inviteToken && !user}
        <AcceptInvitation token={inviteToken} onDone={clearInvite} />
      {:else if !user}
        <Login {onLogin} />
      {:else if view.name === 'reader'}
        <Reader
          bookId={view.bookId}
          format={view.format}
          passage={view.passage}
          onBack={() => {
            if (view.name !== 'reader') return;
            const { bookId, passage } = view;
            view = { name: 'browse' };
            // Back from a search goes to the grid; otherwise the drawer reopens.
            drawerBook = passage ? null : bookId;
          }}
        />
      {:else if view.name === 'admin'}
        <AdminView {user} onBack={() => (view = { name: 'browse' })} />
      {/if}
    </main>

    <Footer />
  </div>
{/if}

{#if prefsOpen && user}
  <PreferencesDialog {user} onUser={(u) => (user = u)} onClose={() => (prefsOpen = false)} />
{/if}
