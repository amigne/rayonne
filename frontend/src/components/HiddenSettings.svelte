<script lang="ts">
  import { hidden } from '../lib/hidden.svelte';
  import { explain, t } from '../lib/i18n';
  import { draft, holdDialog } from '../lib/unsaved.svelte';

  // How long hidden libraries stay shown. It is there for everyone.
  let minutes = $state(hidden.minutes);
  const edited = draft(() => minutes);
  holdDialog(() => edited.changed && 'changes');
  let status = $state('');
  let error = $state('');

  async function save(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    status = error = '';
    try {
      await hidden.setMinutes(minutes);
      edited.saved();
      status = $t('saved');
    } catch (err) {
      error = $explain(err);
    }
  }
</script>

<section aria-labelledby="hidden-settings">
  <h3 id="hidden-settings">{$t('hidden_libraries')}</h3>
  <form onsubmit={save}>
    <label for="hidden-minutes">{$t('hidden_minutes')}</label>
    <div class="row">
      <input
        id="hidden-minutes"
        type="number"
        min="1"
        max="240"
        step="1"
        required
        bind:value={minutes}
        aria-describedby="hidden-minutes-hint"
      />
      <button type="submit">{$t('save')}</button>
    </div>
    <span class="muted hint" id="hidden-minutes-hint">{$t('hidden_minutes_hint')}</span>
    <span class="muted" role="status">{status}</span>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
</section>

<style>
  section {
    margin-top: var(--space-4);
    padding-top: var(--space-4);
    border-top: 1px solid var(--line);
  }
  h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-base);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  .row {
    display: flex;
    gap: var(--space-2);
  }
  .row input {
    width: 6rem;
  }
  .hint {
    font-size: var(--text-sm);
  }
  p {
    margin: 0;
  }
</style>
