<script lang="ts">
  import { api, type SourceSettings } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';

  let settings = $state<SourceSettings | null>(null);
  let openLibrary = $state(true);
  let key = $state('');
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => [openLibrary, key]);

  function show(s: SourceSettings): void {
    settings = s;
    openLibrary = s.open_library;
    key = '';
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetSources()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  async function change(what: Record<string, unknown>): Promise<void> {
    busy = true;
    saved = false;
    error = '';
    try {
      show(await api.adminSetSources(what));
      saved = true;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }

  function save(e: Event): void {
    e.preventDefault();
    void change({ open_library: openLibrary, ...(key && { google_books_key: key }) });
  }
</script>

<h3>{$t('src_settings')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if settings}
  <form onsubmit={save}>
    <p class="muted">{$t('src_settings_hint')}</p>
    <label class="check">
      <input type="checkbox" bind:checked={openLibrary} /> Open Library
    </label>
    <label>
      <span>{$t('src_google_key')} {settings.google_books_key_set ? '✓' : ''}</span>
      <input
        type="password"
        bind:value={key}
        placeholder={settings.google_books_key_set ? $t('leave_blank_keep') : ''}
        autocomplete="new-password"
      />
    </label>
    <p class="muted">{$t(settings.google_books ? 'src_google_on' : 'src_google_off')}</p>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      {#if settings.google_books_key_set}
        <button
          type="button"
          class="ghost"
          onclick={() => change({ google_books_key: '' })}
          disabled={busy}
        >
          {$t('ai_remove_key')}
        </button>
      {/if}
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
  label span,
  .muted {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
</style>
