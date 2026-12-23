<script lang="ts">
  import { api } from '../lib/api';
  import { t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  let {
    libraryId,
    onClose,
    onImported,
  }: { libraryId: string; onClose: () => void; onImported: () => void } = $props();

  let path = $state('');
  let busy = $state(false);
  let error = $state('');
  let report = $state<any>(null);
  let outcome = $state<any>(null);

  async function analyze(e?: Event): Promise<void> {
    e?.preventDefault();
    const p = path.trim();
    if (!p || busy) return;
    busy = true;
    error = '';
    outcome = null;
    report = null;
    try {
      const r = await api.importCalibre(libraryId, p, false);
      report = r.report ?? null;
    } catch (err) {
      error = err instanceof Error ? err.message : $t('error_generic');
    }
    busy = false;
  }

  async function confirm(): Promise<void> {
    if (busy || !path.trim()) return;
    busy = true;
    error = '';
    try {
      const r = await api.importCalibre(libraryId, path.trim(), true);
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
        <li>{$t('import_formats_stored')} : <strong>{outcome.formats_stored}</strong></li>
        <li>{$t('import_covers_stored')} : <strong>{outcome.covers_stored}</strong></li>
      </ul>
      <div class="actions">
        <button type="button" class="primary" onclick={onClose}>{$t('close')}</button>
      </div>
    </div>
  {:else}
    <form class="form" onsubmit={analyze}>
      <label class="field">
        <span>{$t('calibre_path')}</span>
        <input bind:value={path} placeholder="/data/calibre" required autocomplete="off" />
        <small>{$t('calibre_path_hint')}</small>
      </label>

      {#if error}<p class="error">{error}</p>{/if}

      {#if report}
        <div class="report">
          <h3>{$t('import_report')}</h3>
          <ul>
            <li>{$t('import_books')} : <strong>{report.books}</strong></li>
            <li>{$t('import_new')} : <strong>{report.new_books}</strong></li>
            <li>{$t('import_duplicates')} : <strong>{report.duplicate_books}</strong></li>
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
          <button type="submit" class="primary" disabled={busy || !path.trim()}>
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
