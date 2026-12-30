<script lang="ts">
  import { untrack } from 'svelte';
  import { api } from '../lib/api';
  import { browse, type Catalogue, type Library } from '../lib/browse.svelte';
  import { explain, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { draft } from '../lib/unsaved.svelte';
  import Modal from './Modal.svelte';
  import Question from './Question.svelte';

  // Combines libraries, to look at them now or to save them as a catalogue.
  let {
    libraries,
    catalogue,
    onClose,
    onShow,
    onSaved,
  }: {
    libraries: Library[];
    /** The one to change, if any. */
    catalogue?: Catalogue;
    onClose: () => void;
    onShow: (libraries: string[]) => void;
    /** The dialog may have been closed before the answer. */
    onSaved: (id: string, isHere: boolean) => void;
  } = $props();

  let name = $state(untrack(() => catalogue?.name ?? ''));
  let chosen = $state(untrack(() => [...(catalogue?.libraries ?? browse.libraries)]));
  // Once the dialog is closed, nothing says any more which catalogue it was about.
  const title = untrack(() => (catalogue ? 'edit_catalogue' : 'new_catalogue'));
  const edited = draft(() => [name, chosen]);
  let deleting = $state(false);
  const here = presence();
  let busy = $state(false);
  let error = $state('');

  /** Runs a request, then shows the catalogue it is about. */
  async function run(request: () => Promise<string>): Promise<void> {
    busy = true;
    error = '';
    try {
      const id = await request();
      onSaved(id, !here.gone);
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t(title), error);
      busy = false;
    }
  }

  function submit(e: Event): void {
    e.preventDefault();
    if (!name.trim() && !catalogue) return onShow(chosen);
    void run(async () => (await api.saveCatalogue(name, chosen, catalogue?.id)).id);
  }
</script>

<Modal title={$t(title)} {onClose} {busy} changed={edited.changed}>
  <form onsubmit={submit}>
    <fieldset>
      <legend>{$t('libraries')}</legend>
      {#each libraries as library (library.id)}
        <label>
          <input type="checkbox" value={library.id} bind:group={chosen} />{library.name}
        </label>
      {/each}
    </fieldset>
    <label class="name">
      <span>{$t('catalogue_name')}</span>
      <input bind:value={name} maxlength="100" required={!!catalogue} autocomplete="off" />
    </label>
    {#if !catalogue}<p class="muted">{$t('catalogue_hint')}</p>{/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      {#if catalogue}
        <button type="button" class="delete" disabled={busy} onclick={() => (deleting = true)}>
          {$t('delete')}
        </button>
      {/if}
      <button type="button" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
      <button type="submit" class="active" disabled={busy || !chosen.length}>
        {$t(name.trim() || catalogue ? 'save' : 'show')}
      </button>
    </div>
  </form>
</Modal>

{#if deleting && catalogue}
  <Question
    title={$t('catalogue_delete')}
    action={$t('delete')}
    onYes={() => void run(() => api.deleteCatalogue(catalogue.id).then(() => ''))}
    onClose={() => (deleting = false)}
  >
    {$t('catalogue_delete_hint')} <strong>{catalogue.name}</strong>
  </Question>
{/if}

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  fieldset {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-height: 40vh;
    margin: 0;
    padding: 0;
    border: none;
    overflow-y: auto;
  }
  legend,
  .name span {
    padding: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  fieldset label {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    overflow-wrap: anywhere;
  }
  .name {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  p {
    margin: 0;
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  .delete {
    margin-right: auto;
    color: var(--danger);
  }
</style>
