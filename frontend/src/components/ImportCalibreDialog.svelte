<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { api, ApiError, type ImportAnswer, type ImportReport, type ImportView } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { tellLate } from '../lib/late';
  import { inTime } from '../lib/wait';
  import Modal from './Modal.svelte';

  let {
    libraryId,
    serverPaths,
    resume = null,
    onClose,
    onStarted,
    onAccessLeft,
  }: {
    libraryId: string;
    // False when the server does not allow imports from its own folders.
    serverPaths: boolean;
    // The import that needs a new access to its source, instead of a new import.
    resume?: ImportView | null;
    onClose: () => void;
    // The import goes on in the server.
    onStarted: () => void;
    // Once this is closed: Nextcloud did not delete the app password of the import.
    onAccessLeft: () => void;
  } = $props();

  type Source = 'path' | 'nextcloud' | 'webdav';
  const sources = $derived<Source[]>([
    'nextcloud',
    'webdav',
    ...(serverPaths ? (['path'] as const) : []),
  ]);
  const before = untrack(() => resume);
  let source = $state<Source>(before?.source === 'webdav' ? 'webdav' : 'nextcloud');

  // An import keeps the address of its files, and signing in needs that of the Nextcloud.
  const ofFiles = /\/remote\.php\/dav\/files\/[^/]*\/?$/;
  let ncUrl = $state(before?.address?.replace(ofFiles, '') ?? '');
  let ncRemotePath = $state(before?.folder ?? '');
  // The agreement given on the page of Nextcloud, or waited for.
  let access = $state<{ ticket: string; login: string; granted: boolean } | null>(null);
  let accessLeft = $state(false);
  let closed = false;

  let path = $state('');
  let wdUrl = $state(before?.address ?? '');
  let wdUser = $state('');
  let wdPassword = $state('');
  let wdRemotePath = $state(before?.folder ?? '');

  let busy = $state(false);
  /** The import itself is asked for, and not only its report. */
  let starting = $state(false);
  let error = $state('');
  let report = $state<ImportReport | null>(null);

  const waiting = $derived(access !== null && !access.granted);
  const canSubmit = $derived(
    source === 'path'
      ? path.trim().length > 0
      : source === 'nextcloud'
        ? ncUrl.trim().length > 0 && ncRemotePath.trim().length > 0 && !waiting
        : wdUrl.trim().length > 0 &&
          wdUser.trim().length > 0 &&
          wdPassword.length > 0 &&
          wdRemotePath.trim().length > 0,
  );

  function webdavPayload() {
    return {
      url: wdUrl.trim(),
      username: wdUser.trim(),
      password: wdPassword,
      remote_path: wdRemotePath.trim(),
    };
  }

  function runImport(commit: boolean): Promise<ImportAnswer> {
    if (resume && source === 'nextcloud')
      return api
        .resumeImport(libraryId, { ticket: access?.ticket })
        .then((answer) => ({ import: answer.import ?? undefined }));
    if (resume)
      return api
        .resumeImport(libraryId, { username: wdUser.trim(), password: wdPassword })
        .then((answer) => ({ import: answer.import ?? undefined }));
    if (source === 'path') return api.importCalibre(libraryId, path.trim(), commit);
    if (source === 'nextcloud') {
      const nextcloud = { ticket: access?.ticket ?? '', remote_path: ncRemotePath.trim() };
      return api.importCalibreNextcloud(libraryId, nextcloud, commit);
    }
    return api.importCalibreWebdav(libraryId, webdavPayload(), commit);
  }

  /** Gives the access to Nextcloud up, whatever its state. */
  async function leaveNextcloud(): Promise<void> {
    const ticket = access?.ticket;
    access = null;
    // To import, one has to sign in again.
    if (source === 'nextcloud') report = null;
    if (!ticket) return;
    const answer = await api.endNextcloud(libraryId, ticket).catch(() => ({ deleted: false }));
    if (answer.deleted) return;
    if (closed) onAccessLeft();
    else accessLeft = true;
  }

  onDestroy(() => {
    closed = true;
    // Otherwise, what is running does it at its end.
    if (!busy) void leaveNextcloud();
  });

  async function signIn(): Promise<void> {
    busy = true;
    error = '';
    accessLeft = false;
    // Opened at once: browsers refuse it after a wait.
    const tab = window.open('', '_blank');
    try {
      access = { ...(await api.startNextcloud(libraryId, ncUrl.trim())), granted: false };
      if (tab) {
        tab.opener = null;
        tab.location.href = access.login;
      }
    } catch (err) {
      tab?.close();
      error = $explain(err);
    }
    busy = false;
    if (closed) await leaveNextcloud();
    else if (access) await waitForAccess(access.ticket);
  }

  async function waitForAccess(ticket: string): Promise<void> {
    while (access?.ticket === ticket) {
      await new Promise((resolve) => setTimeout(resolve, 2000));
      if (access?.ticket !== ticket) return;
      try {
        const { granted } = await inTime(api.nextcloudState(libraryId, ticket), 30_000);
        if (access?.ticket !== ticket) return;
        if (granted) {
          access.granted = true;
          return await (resume ? confirm() : analyze());
        }
      } catch (err) {
        // The network can come back; an answer of the server is final.
        if (!(err instanceof ApiError) || err.status !== 400) continue;
        if (access?.ticket !== ticket) return;
        error = $explain(err);
        await leaveNextcloud();
      }
    }
  }

  /** After an error, an access that is over is of no use. */
  function isOver(err: unknown): boolean {
    return err instanceof ApiError && !!err.code?.startsWith('nextcloud_');
  }

  function selectSource(s: Source): void {
    if (busy || s === source) return;
    void leaveNextcloud();
    accessLeft = false;
    source = s;
    report = null;
    error = '';
  }

  async function analyze(e?: Event): Promise<void> {
    e?.preventDefault();
    if (!canSubmit || busy) return;
    if (source === 'nextcloud' && !access) return signIn();
    if (resume) return confirm();
    busy = true;
    error = '';
    report = null;
    try {
      const r = await runImport(false);
      report = r.report ?? null;
    } catch (err) {
      error = $explain(err);
      if (isOver(err)) await leaveNextcloud();
    }
    busy = false;
    if (closed) await leaveNextcloud();
  }

  async function confirm(): Promise<void> {
    if (busy || !canSubmit) return;
    busy = starting = true;
    error = '';
    try {
      await runImport(true);
      // The import has it now, and has it deleted at its end.
      access = null;
      busy = false;
      onStarted();
      // Another one can be open since.
      if (!closed) onClose();
      return;
    } catch (err) {
      error = $explain(err);
      if (closed) tellLate($t('import_calibre'), error);
      if (isOver(err)) await leaveNextcloud();
    }
    busy = starting = false;
    if (closed) await leaveNextcloud();
  }
</script>

{#snippet unknown(languages: string[] | undefined)}
  {#if languages?.length}
    <li>{$t('import_unknown_languages')}{$t('colon')} <strong>{languages.join(', ')}</strong></li>
  {/if}
{/snippet}

<Modal title={$t('import_calibre')} {onClose} busy={starting}>
  {#if accessLeft}<p class="error" role="alert">{$t('nextcloud_access_left')}</p>{/if}
  <form class="form" onsubmit={analyze}>
    {#if resume}
      <p class="granted">{$t('import_access_again')}</p>
    {:else}
      <div class="sources" role="tablist" aria-label={$t('import_source')}>
        {#each sources as s (s)}
          <button
            type="button"
            role="tab"
            aria-selected={source === s}
            class={source === s ? 'active' : ''}
            onclick={() => selectSource(s)}
          >
            {$t(`import_source_${s}`)}
          </button>
        {/each}
      </div>
    {/if}

    {#if source === 'path'}
      <label class="field">
        <span>{$t('calibre_path')}</span>
        <input
          bind:value={path}
          placeholder="my-library"
          autocomplete="off"
          oninput={() => (report = null)}
          disabled={busy}
        />
        <small>{$t('calibre_path_hint')}</small>
      </label>
    {:else if source === 'nextcloud'}
      <label class="field">
        <span>{$t('nextcloud_url')}</span>
        <input
          bind:value={ncUrl}
          type="url"
          placeholder="https://cloud.example.org"
          autocomplete="off"
          disabled={busy || access !== null || !!resume}
        />
        <small>{$t('nextcloud_url_hint')}</small>
      </label>
      <label class="field">
        <span>{$t('nextcloud_folder')}</span>
        <input
          bind:value={ncRemotePath}
          placeholder="/Calibre"
          autocomplete="off"
          oninput={() => (report = null)}
          disabled={busy || waiting || !!resume}
        />
        <small>{$t('nextcloud_folder_hint')}</small>
      </label>
      {#if access && waiting}
        <div class="waiting" role="status">
          <p>{$t('nextcloud_waiting')}</p>
          <a href={access.login} target="_blank" rel="noopener noreferrer">
            {$t('nextcloud_open')}
          </a>
        </div>
      {:else if access}
        <p class="granted" role="status">{$t('nextcloud_granted')}</p>
      {/if}
    {:else}
      <label class="field">
        <span>{$t('webdav_url')}</span>
        <input
          bind:value={wdUrl}
          type="url"
          placeholder="https://nas.example.org/webdav"
          autocomplete="off"
          oninput={() => (report = null)}
          disabled={busy || !!resume}
        />
        <small>{$t('webdav_url_hint')}</small>
      </label>
      <label class="field">
        <span>{$t('webdav_username')}</span>
        <input
          bind:value={wdUser}
          autocomplete="off"
          oninput={() => (report = null)}
          disabled={busy}
        />
      </label>
      <label class="field">
        <span>{$t('webdav_password')}</span>
        <input bind:value={wdPassword} type="password" autocomplete="new-password" />
        <small>{$t('webdav_password_hint')}</small>
      </label>
      <label class="field">
        <span>{$t('webdav_remote_path')}</span>
        <input
          bind:value={wdRemotePath}
          placeholder="/Calibre"
          autocomplete="off"
          oninput={() => (report = null)}
          disabled={busy || !!resume}
        />
        <small>{$t('webdav_remote_path_hint')}</small>
      </label>
    {/if}

    {#if error}<p class="error" role="alert">{error}</p>{/if}

    {#if report}
      <div class="report">
        <h3>{$t('import_report')}</h3>
        <ul>
          <li>{$t('import_books')}{$t('colon')} <strong>{report.books}</strong></li>
          <li>{$t('import_new')}{$t('colon')} <strong>{report.new_books}</strong></li>
          <li>{$t('import_duplicates')}{$t('colon')} <strong>{report.duplicate_books}</strong></li>
          {#if report.trashed_books}
            <li>{$t('import_trashed')}{$t('colon')} <strong>{report.trashed_books}</strong></li>
          {/if}
          <li>{$t('import_authors')}{$t('colon')} <strong>{report.distinct_authors}</strong></li>
          <li>{$t('import_series')}{$t('colon')} <strong>{report.distinct_series}</strong></li>
          <li>{$t('import_formats')}{$t('colon')} <strong>{report.formats}</strong></li>
          {@render unknown(report.unknown_languages)}
        </ul>
        <p>{$t('import_background')}</p>
        {#if report.duplicates?.length}
          <details>
            <summary>{$t('import_duplicate_list')} ({report.duplicates.length})</summary>
            <ul class="dups">
              {#each report.duplicates as d, i (i)}<li>{d}</li>{/each}
            </ul>
          </details>
        {/if}
      </div>
    {/if}

    <div class="actions">
      <button type="button" disabled={starting} onclick={onClose}>{$t('cancel')}</button>
      {#if waiting}
        <button type="button" class="primary" onclick={leaveNextcloud}>
          {$t('nextcloud_give_up')}
        </button>
      {:else if report}
        <button type="button" onclick={() => analyze()} disabled={busy}>
          {$t('reanalyze')}
        </button>
        <button type="button" class="primary" onclick={confirm} disabled={busy}>
          {$t('confirm_import')}
        </button>
      {:else}
        <button type="submit" class="primary" disabled={busy || !canSubmit}>
          {#if source === 'nextcloud' && !access}
            {$t('nextcloud_sign_in')}
          {:else}
            {$t(resume ? 'import_go_on' : busy ? 'analyzing' : 'analyze')}
          {/if}
        </button>
      {/if}
    </div>
  </form>
</Modal>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .sources {
    display: flex;
    gap: var(--space-1);
    padding: var(--space-0);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--surface-2);
  }
  .sources button {
    flex: 1;
    padding: var(--space-2) var(--space-2);
    border: none;
    background: transparent;
    border-radius: var(--radius-sm);
    cursor: pointer;
    color: inherit;
    font: inherit;
  }
  .sources button.active {
    background: var(--surface);
    font-weight: var(--weight-bold);
    box-shadow: var(--shadow-sm);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .field span {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .field small {
    color: var(--muted);
    font-size: var(--text-xs);
  }
  .waiting p,
  .granted {
    margin: 0;
  }
  .waiting {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .report h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-base);
  }
  .report ul {
    margin: 0;
    padding-left: var(--space-4);
  }
  .dups {
    max-height: 9rem;
    overflow: auto;
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-1);
  }
  .error {
    margin: 0;
  }
</style>
