<script lang="ts">
  import { api } from '../lib/api';
  import { currentView, sameView, showView, type View } from '../lib/browse.svelte';
  import { explain, t } from '../lib/i18n';
  import { tellLate } from '../lib/late';
  import ChipSelect from './ChipSelect.svelte';
  import Modal from './Modal.svelte';
  import Question from './Question.svelte';

  // Goes back to a saved mode, with its filters and sorting.
  let { onShow }: { onShow: () => void } = $props();

  let views = $state.raw<View[]>([]);
  let managing = $state(false);
  /** How many times the dialog was closed: an answer can come later. */
  let closed = 0;
  let deleting = $state.raw<View | null>(null);
  let name = $state('');
  let busy = $state(false);
  let error = $state('');

  const now = $derived(currentView());
  const shown = $derived(views.find((view) => sameView(view.settings, now)));
  const replaced = $derived(views.some((view) => view.name === name.trim()));

  async function load(): Promise<void> {
    views = (await api.views()).views;
  }
  $effect(() => {
    load().catch(() => {});
  });

  function choose(e: Event & { currentTarget: HTMLSelectElement }): void {
    const chosen = e.currentTarget.value;
    e.currentTarget.value = shown?.id ?? '';
    const view = views.find((v) => v.id === chosen);
    if (view) {
      showView(view.settings);
      onShow();
    } else if (chosen === 'manage') {
      name = shown?.name ?? '';
      error = '';
      managing = true;
    }
  }

  function close(): void {
    managing = false;
    closed += 1;
  }

  /** Whether it is done, with the dialog still there. */
  async function run(request: () => Promise<unknown>): Promise<boolean> {
    const before = closed;
    busy = true;
    error = '';
    try {
      await request();
      await load();
      return closed === before;
    } catch (e) {
      const why = $explain(e);
      if (closed === before) error = why;
      else tellLate($t('views'), why);
      return false;
    } finally {
      busy = false;
    }
  }

  const remove = ({ id }: View): Promise<boolean> => run(() => api.deleteView(id));

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    if (await run(() => api.saveView(name, now))) close();
  }
</script>

<ChipSelect>
  <select
    class={['chip', shown && 'on']}
    value={shown?.id ?? ''}
    onchange={choose}
    aria-label={$t('views')}
  >
    <option value="">{$t('views')}</option>
    {#each views as view (view.id)}
      <option value={view.id}>{view.name}</option>
    {/each}
    <option value="manage">{$t('manage_views')}</option>
  </select>
</ChipSelect>

{#if managing}
  <Modal title={$t('views')} onClose={close} {busy}>
    <form onsubmit={save}>
      <label for="view-name">{$t('view_name')}</label>
      <div class="row">
        <input id="view-name" bind:value={name} maxlength="100" required autocomplete="off" />
        <button type="submit" class="active" disabled={busy || !name.trim()}>
          {$t(replaced ? 'replace' : 'save')}
        </button>
      </div>
      <p class="muted">{$t('view_hint')}</p>
    </form>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if views.length}
      <ul>
        {#each views as view (view.id)}
          <li class="row">
            <span>{view.name}</span>
            <button
              disabled={busy}
              aria-label={`${$t('delete')} ${view.name}`}
              onclick={() => (deleting = view)}
            >
              {$t('delete')}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </Modal>
{/if}
{#if deleting}
  <Question
    title={$t('view_delete')}
    action={$t('delete')}
    onYes={() => deleting && void remove(deleting)}
    onClose={() => (deleting = null)}
  >
    {$t('view_delete_hint')} <strong>{deleting.name}</strong>
  </Question>
{/if}

<style>
  label {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .row {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .row input,
  .row span {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  p {
    margin: var(--space-2) 0 0;
    font-size: var(--text-sm);
  }
  ul {
    margin: var(--space-4) 0 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: var(--space-2) 0;
    border-top: 1px solid var(--line);
  }
</style>
