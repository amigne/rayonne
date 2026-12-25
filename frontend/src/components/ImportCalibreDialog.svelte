<script lang="ts">
  import { api, type ImportAnswer, type ImportOutcome, type ImportReport } from '../lib/api';
  import { t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  let {
    libraryId,
    serverPaths,
    onClose,
    onImported,
  }: {
    libraryId: string;
    // False when the server does not allow imports from its own folders.
    serverPaths: boolean;
    onClose: () => void;
    onImported: () => void;
  } = $props();

  type Source = 'path' | 'webdav';
  let source = $state<Source>('webdav');

  let path = $state('');
  let wdUrl = $state('');
  let wdUser = $state('');
  let wdPassword = $state('');
  let wdRemotePath = $state('');

  let busy = $state(false);
  let error = $state('');
  let report = $state<ImportReport | null>(null);
  let outcome = $state<ImportOutcome | null>(null);

  const canSubmit = $derived(
    source === 'path'
      ? path.trim().length > 0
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
    return source === 'path'
      ? api.importCalibre(libraryId, path.trim(), commit)
      : api.importCalibreWebdav(libraryId, webdavPayload(), commit);
  }

  function selectSource(s: Source): void {
    if (busy) return;
    source = s;
    report = null;
    outcome = null;
    error = '';
  }

  async function analyze(e?: Event): Promise<void> {
    e?.preventDefault();
    if (!canSubmit || busy) return;
    busy = true;
    error = '';
    outcome = null;
    report = null;
    try {
      const r = await runImport(false);
      report = r.report ?? null;
    } catch (err) {
      error = err instanceof Error ? err.message : $t('error_generic');
    }
    busy = false;
  }

  async function confirm(): Promise<void> {
    if (busy || !canSubmit) return;
    busy = true;
    error = '';
    try {
      const r = await runImport(true);
      outcome = r.outcome ?? null;
      onImported();
    } catch (err) {
      error = err instanceof Error ? err.message : $t('error_generic');
    }
    busy = false;
  }
</script>

<Modal title={$t('import_calibre')} {onClose}>
  {#if outcome}
    <div class="result">
      <p class="ok">{$t('import_done')}</p>
      <ul>
        <li>{$t('import_imported')} : <strong>{outcome.imported}</strong></li>
        <li>{$t('import_skipped')} : <strong>{outcome.skipped_duplicates}</strong></li>
        {#if outcome.skipped_trashed}
          <li>{$t('import_trashed')} : <strong>{outcome.skipped_trashed}</strong></li>
        {/if}
        <li>{$t('import_formats_stored')} : <strong>{outcome.formats_stored}</strong></li>
        <li>{$t('import_covers_stored')} : <strong>{outcome.covers_stored}</strong></li>
      </ul>
      <div class="actions">
        <button type="button" class="primary" onclick={onClose}>{$t('close')}</button>
      </div>
    </div>
  {:else}
    <form class="form" onsubmit={analyze}>
      {#if serverPaths}
        <div class="sources" role="tablist" aria-label={$t('import_source')}>
          <button
            type="button"
            role="tab"
            aria-selected={source === 'path'}
            class={source === 'path' ? 'active' : ''}
            onclick={() => selectSource('path')}
          >
            {$t('import_source_path')}
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={source === 'webdav'}
            class={source === 'webdav' ? 'active' : ''}
            onclick={() => selectSource('webdav')}
          >
            {$t('import_source_webdav')}
          </button>
        </div>
      {/if}

      {#if source === 'path'}
        <label class="field">
          <span>{$t('calibre_path')}</span>
          <input bind:value={path} placeholder="my-library" autocomplete="off" />
          <small>{$t('calibre_path_hint')}</small>
        </label>
      {:else}
        <label class="field">
          <span>{$t('webdav_url')}</span>
          <input
            bind:value={wdUrl}
            type="url"
            placeholder="https://cloud.exemple.org/remote.php/dav/files/alice"
            autocomplete="off"
          />
          <small>{$t('webdav_url_hint')}</small>
        </label>
        <label class="field">
          <span>{$t('webdav_username')}</span>
          <input bind:value={wdUser} autocomplete="off" />
        </label>
        <label class="field">
          <span>{$t('webdav_password')}</span>
          <input bind:value={wdPassword} type="password" autocomplete="new-password" />
          <small>{$t('webdav_password_hint')}</small>
        </label>
        <label class="field">
          <span>{$t('webdav_remote_path')}</span>
          <input bind:value={wdRemotePath} placeholder="/Calibre" autocomplete="off" />
          <small>{$t('webdav_remote_path_hint')}</small>
        </label>
      {/if}

      {#if error}<p class="error">{error}</p>{/if}

      {#if report}
        <div class="report">
          <h3>{$t('import_report')}</h3>
          <ul>
            <li>{$t('import_books')} : <strong>{report.books}</strong></li>
            <li>{$t('import_new')} : <strong>{report.new_books}</strong></li>
            <li>{$t('import_duplicates')} : <strong>{report.duplicate_books}</strong></li>
            {#if report.trashed_books}
              <li>{$t('import_trashed')} : <strong>{report.trashed_books}</strong></li>
            {/if}
            <li>{$t('import_authors')} : <strong>{report.distinct_authors}</strong></li>
            <li>{$t('import_series')} : <strong>{report.distinct_series}</strong></li>
            <li>{$t('import_formats')} : <strong>{report.formats}</strong></li>
          </ul>
          {#if report.duplicates?.length}
            <details>
              <summary>{$t('import_duplicate_list')} ({report.duplicates.length})</summary>
              <ul class="dups">
                {#each report.duplicates as d (d)}<li>{d}</li>{/each}
              </ul>
            </details>
          {/if}
        </div>
      {/if}

      <div class="actions">
        <button type="button" onclick={onClose}>{$t('cancel')}</button>
        {#if report}
          <button type="button" onclick={() => analyze()} disabled={busy}>
            {$t('reanalyze')}
          </button>
          <button type="button" class="primary" onclick={confirm} disabled={busy}>
            {busy ? $t('importing') : $t('confirm_import')}
          </button>
        {:else}
          <button type="submit" class="primary" disabled={busy || !canSubmit}>
            {busy ? $t('analyzing') : $t('analyze')}
          </button>
        {/if}
      </div>
    </form>
  {/if}
</Modal>

<style>
  .form,
  .result {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }
  .sources {
    display: flex;
    gap: 0.25rem;
    padding: 0.2rem;
    border: 1px solid var(--line, #ccc);
    border-radius: var(--radius, 0.5rem);
    background: var(--surface-2, var(--surface, #f5f5f5));
  }
  .sources button {
    flex: 1;
    padding: 0.4rem 0.6rem;
    border: none;
    background: transparent;
    border-radius: var(--radius-sm, 0.35rem);
    cursor: pointer;
    color: inherit;
    font: inherit;
  }
  .sources button.active {
    background: var(--surface, #fff);
    font-weight: var(--weight-bold, 600);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  .field span {
    font-size: 0.85rem;
    color: var(--muted, #666);
  }
  .field small {
    color: var(--muted, #666);
    font-size: 0.78rem;
  }
  .report h3 {
    margin: 0 0 0.4rem;
    font-size: 0.95rem;
  }
  .report ul,
  .result ul {
    margin: 0;
    padding-left: 1.1rem;
  }
  .dups {
    max-height: 9rem;
    overflow: auto;
    font-size: 0.82rem;
  }
  .ok {
    margin: 0;
    font-weight: 600;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
    margin-top: 0.25rem;
  }
  .error {
    margin: 0;
    color: var(--danger, #c0392b);
  }
</style>
