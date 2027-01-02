<script lang="ts">
  import { untrack } from 'svelte';
  import { api, ApiError, getToken, setToken, TOKEN_KEY, type User } from './lib/api';
  import { explain, fill, t } from './lib/i18n';
  import { browse, forgetBrowsing, place } from './lib/browse.svelte';
  import { choiceShown, forgetKept, forgetTab, recall } from './lib/kept';
  import { hidden } from './lib/hidden.svelte';
  import { isAdminAddress } from './lib/admin';
  import { covers } from './lib/covers';
  import { dragEnded, dragStarted, ignoreDrop } from './lib/drop';
  import { moves } from './lib/moves.svelte';
  import { notices } from './lib/notices.svelte';
  import { takeReading } from './lib/parts';
  import { askedIn } from './lib/connect';
  import type { Destination } from './lib/search';
  import { unsaved } from './lib/unsaved.svelte';
  import MoveBookDialog from './components/MoveBookDialog.svelte';
  import Notices from './components/Notices.svelte';
  import UnsavedDialog from './components/UnsavedDialog.svelte';
  import Login from './components/Login.svelte';
  import Browse from './components/Browse.svelte';
  import Detail from './components/Detail.svelte';
  import Reader from './components/Reader.svelte';
  import Footer from './components/Footer.svelte';
  import HideNow from './components/HideNow.svelte';
  import ShowHiddenDialog from './components/ShowHiddenDialog.svelte';
  import ImportReminder from './components/ImportReminder.svelte';
  import ThemeToggle from './components/ThemeToggle.svelte';
  import AccountMenu from './components/AccountMenu.svelte';
  import PreferencesDialog from './components/PreferencesDialog.svelte';
  import AdminView from './components/AdminView.svelte';
  import ConnectAssistant from './components/ConnectAssistant.svelte';
  import ChoosePassword from './components/ChoosePassword.svelte';
  import AcceptInvitation from './components/AcceptInvitation.svelte';

  let user = $state<User | null>(null);
  let ready = $state(false);
  /** Why the server does not tell who is here: the session may still be good. */
  let unreachable = $state('');
  let prefsOpen = $state(false);
  let showHidden = $state(false);
  /** The book shown in the right-side drawer, over the browse grid. */
  let drawerBook = $state<string | null>(null);
  // Link to a book, such as those that assistants give: ?book=<id>, kept while signing in.
  let linked = new URLSearchParams(window.location.search).get('book');
  let browseView = $state<Browse>();

  /** An assistant opened this page to connect. It has nothing else. */
  const connecting = askedIn(window.location);

  // Link of an invitation: ?invite=<token> opens the page that creates the account.
  let inviteToken = $state(new URLSearchParams(window.location.search).get('invite') ?? '');
  function forgetParameter(name: string): void {
    const url = new URL(window.location.href);
    url.searchParams.delete(name);
    window.history.replaceState({}, '', url);
  }
  function clearInvite(): void {
    inviteToken = '';
    forgetParameter('invite');
  }

  // Link to choose a new password: ?password=<token>, whoever is signed in here.
  const passwordToken = new URLSearchParams(window.location.search).get('password');
  function passwordChosen(): void {
    setToken(null);
    forgetKept();
    leavePassword();
  }
  const leavePassword = (): void => window.location.assign('/');

  type View =
    | { name: 'browse' }
    // Goes back to the search if it `found` the place, or else to the record.
    | { name: 'reader'; bookId: string; format: string; passage?: Destination; found?: boolean }
    | { name: 'admin' };

  /** What the reader was closed on: the server may still be saving it. */
  let justRead = $state<{ bookId: string; format: string } | null>(null);

  /** The administration page is found again when it is loaded again. */
  const firstView = (u: User): View => ({
    name: u.is_global_admin && isAdminAddress(window.location.hash) ? 'admin' : 'browse',
  });
  let view = $state<View>({ name: 'browse' });
  const toBooks = (): void =>
    unsaved.leave(() => {
      if (connecting) window.location.assign('/');
      view = { name: 'browse' };
    });

  async function start(): Promise<void> {
    ready = false;
    unreachable = '';
    const token = getToken();
    try {
      if (token) onLogin(await api.me());
    } catch (e) {
      if (!(e instanceof ApiError) || e.status !== 401) unreachable = $explain(e);
      // The session is over, unless someone signed in since: the next person may be another one.
      else if (!getToken() || getToken() === token) {
        setToken(null);
        forgetKept();
      }
    }
    ready = true;
  }
  $effect(() => {
    untrack(start);
  });

  // A book went to another library: it is no longer where the list and the drawer show it.
  $effect(() => {
    if (!moves.done) return;
    untrack(() => {
      if (drawerBook && moves.last.includes(drawerBook)) drawerBook = null;
      void browseView?.refresh();
    });
  });

  /** Loads the page again at its start: nothing of what it had stays, nor does *Back* show it. */
  function startAfresh(): void {
    forgetBrowsing();
    forgetKept();
    leaving = true;
    window.location.replace('/');
  }
  // What this page has open stays shown. A catalogue is not a library.
  $effect(() => {
    if (!user) return;
    const book = view.name === 'reader' ? view.bookId : view.name === 'browse' && drawerBook;
    const isOne = view.name === 'browse' && !browse.catalogue && browse.libraries.length === 1;
    const what = book ? { book } : isOne ? { library: browse.libraries[0] } : {};
    untrack(() => hidden.open(what));
  });
  $effect(() => {
    if (hidden.came) untrack(() => void browseView?.refreshLibraries());
  });
  /** Some went, and the page is still to be loaded again: what is open here is not of them. */
  let toClean = $state(false);
  $effect(() => {
    if (!hidden.went) return;
    untrack(() => {
      covers.clear();
      notices.clear();
      moves.cancel();
      void browseView?.refreshLibraries();
      toClean = true;
    });
  });
  $effect(() => {
    // Someone who reads, or who writes something, is not interrupted.
    if (toClean && view.name !== 'reader' && !drawerBook && !unsaved.onPage) untrack(startAgain);
  });

  function onLogin(u: User): void {
    recall(u.id);
    user = u;
    if (!connecting) void hidden.start(startAfresh);
    view = firstView(u);
    const reading = takeReading();
    if (linked) {
      drawerBook = linked;
      linked = null;
      forgetParameter('book');
    } else if (reading) {
      view = { name: 'reader', ...reading };
    }
    if (u.tokens_ending.length) {
      const names = u.tokens_ending.join(', ');
      notices.add({ text: $fill($t('token_ending'), { names }), error: false });
    }
  }

  /** The page is loaded again for someone else: nothing of it can stay. */
  let leaving = false;
  function startAgain(): void {
    leaving = true;
    window.location.reload();
  }

  async function logout(): Promise<void> {
    try {
      await api.logout();
    } catch (e) {
      // The session would stay open on the server, unless it is already over there.
      if (!(e instanceof ApiError) || e.status !== 401) {
        notices.add({ text: `${$t('sign_out_failed')} ${$explain(e)}`, error: true });
        return;
      }
    }
    setToken(null);
    user = null;
    drawerBook = null;
    forgetBrowsing();
    forgetKept();
    notices.clear();
    moves.cancel();
    // What is still in progress must not go on with the account of the next person.
    startAgain();
  }

  /** Someone signed in or out in another tab: this one would act with their account. */
  function onStorage(e: StorageEvent): void {
    if ((e.key === TOKEN_KEY || e.key === null) && e.oldValue !== e.newValue) {
      forgetTab();
      startAgain();
    }
  }
</script>

<svelte:window
  onstorage={onStorage}
  onbeforeunload={(e) => {
    if (unsaved.onPage && !leaving && !hidden.covered) e.preventDefault();
  }}
  onkeydowncapture={(e) => hidden.onKey(e)}
  onpageshow={(e) => {
    // *Back* brings the page as it was, long ago maybe.
    if (e.persisted && hidden.libraries.length) startAfresh();
  }}
  ondragstart={dragStarted}
  ondragend={dragEnded}
  onpointerdowncapture={dragEnded}
  onpointermovecapture={dragEnded}
  ondragover={ignoreDrop}
  ondrop={ignoreDrop}
/>

<svelte:document onvisibilitychange={() => !document.hidden && hidden.check()} />

{#if hidden.covered}
  <!-- Before anything else, warnings included: nothing stays on screen. -->
  {#if hidden.failed}
    <div class="why" role="alert">
      <p class="error">{$t('hidden_failed')}</p>
      <button class="primary" onclick={() => hidden.hideNow()}>{$t('part_retry')}</button>
    </div>
  {/if}
{:else if ready && user && view.name === 'browse' && !connecting && !passwordToken && !inviteToken}
  <!-- The main view has the whole window, with its own sidebar and top bar. -->
  <Browse
    bind:this={browseView}
    {user}
    onAdmin={() => (view = { name: 'admin' })}
    onLogout={logout}
    onPreferences={() => (prefsOpen = true)}
    onShowHidden={() => (showHidden = true)}
    covered={drawerBook !== null}
    onOpen={(id) => (drawerBook = id)}
    onRead={(id, format, passage) =>
      (view = { name: 'reader', bookId: id, format, passage, found: true })}
  />
  {#if drawerBook}
    <!-- The book opens in a drawer, over the list. -->
    <Detail
      bookId={drawerBook}
      justRead={justRead?.bookId === drawerBook ? justRead.format : undefined}
      onRead={(id, format, passage) => {
        drawerBook = null;
        view = { name: 'reader', bookId: id, format, passage };
      }}
      onClose={() => {
        drawerBook = null;
        justRead = null;
      }}
      onChanged={() => void browseView?.refresh()}
      onOpen={(id) => (drawerBook = id)}
      onPublication={(name) => {
        drawerBook = null;
        browseView?.showPublication(name);
      }}
    />
  {/if}
{:else}
  <div class="app">
    <header class="appbar">
      <button class="brand" onclick={toBooks} aria-label="Rayonne">
        <span class="brand__mark" aria-hidden="true">R</span>
        <span class="brand__name">Rayonne</span>
      </button>
      <div class="spacer"></div>
      {#if user && !connecting}
        <HideNow />
        <ImportReminder
          onShow={(library) =>
            unsaved.leave(() => {
              browse.catalogue = browse.query = '';
              // Not what was on screen before the page was loaded again.
              choiceShown();
              place.current = null;
              browse.libraries = [library];
              view = { name: 'browse' };
            })}
        />
      {/if}
      <ThemeToggle />
      {#if user && !connecting}
        <AccountMenu
          {user}
          onAdmin={() => (view = { name: 'admin' })}
          onLogout={() => unsaved.leave(logout)}
          onPreferences={() => (prefsOpen = true)}
          onShowHidden={() => (showHidden = true)}
        />
      {/if}
    </header>

    <main class="content">
      {#if !ready}
        <p class="muted">{$t('loading')}</p>
      {:else if passwordToken}
        <ChoosePassword token={passwordToken} onDone={passwordChosen} onBack={leavePassword} />
      {:else if unreachable}
        <div class="why" role="alert">
          <p class="error">{$t('server_missing')} {unreachable}</p>
          <button class="primary" onclick={start}>{$t('part_retry')}</button>
        </div>
      {:else if inviteToken && user}
        <div class="why" role="alert">
          <p>{$fill($t('invitation_signed_in'), { email: user.email })}</p>
          <button class="primary" onclick={logout}>{$t('sign_out')}</button>
          <button onclick={clearInvite}>{$t('back')}</button>
        </div>
      {:else if inviteToken}
        <AcceptInvitation token={inviteToken} onDone={clearInvite} />
      {:else if !user}
        {#if connecting}<p class="why">{$t('connect_sign_in')}</p>{/if}
        <Login {onLogin} />
      {:else if connecting}
        <ConnectAssistant asked={connecting} {user} onLogout={logout} />
      {:else if view.name === 'reader'}
        <Reader
          bookId={view.bookId}
          format={view.format}
          passage={view.passage}
          onBack={() => {
            if (view.name !== 'reader') return;
            const { bookId, format, found } = view;
            view = { name: 'browse' };
            justRead = { bookId, format };
            // Back from a search goes to the grid; otherwise the drawer reopens.
            drawerBook = found ? null : bookId;
          }}
        />
      {:else if view.name === 'admin'}
        <AdminView {user} onBack={toBooks} />
      {/if}
    </main>

    <Footer />
  </div>
{/if}

{#if !hidden.covered}
  <UnsavedDialog />
  <!-- Over a page of the administration, there is no drawer to open a book in. -->
  <Notices
    onOpen={view.name === 'browse' && !inviteToken
      ? (id) => {
          // What is typed in the book on screen would be lost.
          if (id !== drawerBook) unsaved.leave(() => (drawerBook = id));
        }
      : undefined}
  />
  {#if moves.asked}
    {#key moves.asked}<MoveBookDialog asked={moves.asked} />{/key}
  {/if}

  {#if prefsOpen && user}
    <PreferencesDialog {user} onUser={(u) => (user = u)} onClose={() => (prefsOpen = false)} />
  {/if}
  {#if showHidden && user}
    <ShowHiddenDialog email={user.email} onClose={() => (showHidden = false)} />
  {/if}
{/if}

<style>
  .why {
    margin: var(--space-4) auto 0;
    text-align: center;
  }
</style>
