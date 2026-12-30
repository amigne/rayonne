<script lang="ts">
  import { api } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';

  // How many books that no library has are recommended.
  let source = $state<string | null>(null);
  let share = $state(0);
  let ready = $state(false);
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => share);

  function show(settings: { source: string | null; share: number }): void {
    ({ source, share } = settings);
    ready = true;
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetAbsent()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    busy = true;
    saved = false;
    error = '';
    try {
      show(await api.adminSetAbsent({ share }));
      saved = true;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }
</script>

<h3>{$t('absent_settings')}</h3>
{#if ready}
  <form onsubmit={save} oninput={() => (saved = false)}>
    <p class="muted">{$t('absent_settings_hint')}</p>
    {#if !source}<p class="muted">{$t('absent_no_source')}</p>{/if}
    <label class="share">
      <span>{$t('absent_share')}</span>
      <input type="number" min="0" max="100" step="1" required bind:value={share} />
    </label>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      <span role="status">{saved ? $t('saved') : ''}</span>
    </div>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
{:else if error}
  <p class="error" role="alert">{error}</p>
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
    max-width: 40rem;
  }
  .share input {
    width: 6rem;
  }
  label span,
  .muted {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .error {
    margin: 0;
  }
</style>
