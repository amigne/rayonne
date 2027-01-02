<script lang="ts">
  import { api } from '../lib/api';
  import { coversReplaced } from '../lib/books.svelte';
  import type { CompletionState } from '../lib/completion';
  import { countBooks, explain, fill, locale, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { repeat } from '../lib/repeat';
  import Modal from './Modal.svelte';

  // New books completed by themselves: turns it on and off, starts it for books that
  // are already there, and undoes what it did.
  let {
    libraryId,
    filters,
    chosen,
    total,
    onChanged,
    onClose,
  }: {
    libraryId: string;
    /** Those that choose the documents on screen. */
    filters: [string, string][];
    /** The documents chosen one by one, if any. */
    chosen: string[] | null;
    /** How many documents are on screen. */
    total: number;
    /** Books have changed. */
    onChanged: () => void;
    onClose: () => void;
  } = $props();

  let completion = $state.raw<CompletionState | null>(null);
  const here = presence();
  let busy = $state(false);
  let error = $state('');
  /** Why what is on screen could not be refreshed, the last time. */
  let stale = $state('');
  /** The run that is about to be undone. */
  let undoing = $state('');

  const count = $derived(chosen?.length ?? total);
  const date = $derived(
    new Intl.DateTimeFormat($locale, { dateStyle: 'medium', timeStyle: 'short' }),
  );
  const number = $derived(new Intl.NumberFormat($locale));
  const money = $derived(
    new Intl.NumberFormat($locale, {
      style: 'currency',
      currency: 'USD',
      maximumSignificantDigits: 2,
    }),
  );
  /** What is left to do, to notice when books change. */
  const undoings = ({ runs }: CompletionState): number =>
    runs.reduce((sum, run) => sum + run.undoing, 0);
  const left = (now: CompletionState): number => now.waiting + undoings(now);

  async function load(): Promise<void> {
    try {
      const now = await api.completion(libraryId);
      const moved = completion && left(now) < left(completion);
      const undone = completion && undoings(now) < undoings(completion);
      completion = now;
      stale = '';
      // Their covers are again those from before.
      if (undone) coversReplaced();
      if (moved) onChanged();
    } catch (e) {
      stale = $explain(e);
    }
  }
  $effect(() => {
    return repeat(load, 3000);
  });

  async function change(what: () => Promise<unknown>): Promise<void> {
    busy = true;
    error = '';
    try {
      await what();
      undoing = '';
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t('completion'), error);
    }
    await load();
    busy = false;
  }
</script>

<Modal title={$t('completion')} {onClose} {busy} wide>
  <p class="muted">{$t('completion_about')}</p>
  {#if error || stale}<p class="error" role="alert">{error || stale}</p>{/if}
  {#if completion}
    <label class="switch">
      <input
        type="checkbox"
        disabled={busy}
        bind:checked={
          () => completion?.enabled ?? false,
          (enabled) => void change(() => api.setCompletion(libraryId, { enabled }))
        }
      />
      {$t('completion_enabled')}
    </label>
    {#if completion.sources.length}
      <p class="muted">
        {$t('src_sent')}
        {$t('src_sources')}{$t('colon')}
        {completion.sources.map((source) => `${source.name} (${source.server})`).join(', ')}.
      </p>
    {:else}
      <p class="muted">{$t('completion_no_source')}</p>
    {/if}
    {#if completion.periodical_sources.length}
      <p class="muted">
        {$t('src_sent_issues')}
        {$t('src_sources')}{$t('colon')}
        {completion.periodical_sources.map(({ name, server }) => `${name} (${server})`).join(', ')}.
      </p>
    {/if}
    {#if completion.ai}
      <label class="switch">
        <input
          type="checkbox"
          disabled={busy}
          bind:checked={
            () => completion?.ai?.enabled ?? false,
            (ai) => void change(() => api.setCompletion(libraryId, { ai }))
          }
        />
        {$t('completion_ai')}
      </label>
      <p class="muted">
        {$t('completion_ai_hint')}
        {$t('src_ai')}
        {completion.ai.model} ({completion.ai.server}).
      </p>
      {#if completion.ai.enabled}
        <label class="switch">
          <input
            type="checkbox"
            disabled={busy}
            bind:checked={
              () => completion?.ai?.unknown ?? false,
              (unknown) => void change(() => api.setCompletion(libraryId, { unknown }))
            }
          />
          {$t('completion_unknown')}
        </label>
        <p class="muted">{$t('completion_unknown_hint')}</p>
      {/if}
    {/if}

    <h3>{$t('completion_existing')}</h3>
    <p class="muted">{$t('completion_existing_hint')}</p>
    {#if completion.ai?.enabled && count}
      {const { tokens, dollars, measured, left } = $derived(completion.ai)}
      <p>
        {$t('completion_cost')}
        {number.format(tokens * count)}
        {$t('batch_tokens')}, {dollars === null
          ? $t('batch_no_price')
          : `${$t('batch_about')} ${money.format(dollars * count)}`}.
        <span class="muted">{$t(measured ? 'batch_measured' : 'batch_rough')}</span>
      </p>
      {#if left !== null && left < tokens * count}
        <p class="muted">{$fill($t('completion_over_limit'), { left })}</p>
      {/if}
    {/if}
    {#if completion.comics_in_a_day}
      <p class="muted">
        {$fill($t('comics_in_a_day'), { count: completion.comics_in_a_day })}
        {$t('comics_wait')}
      </p>
    {/if}
    <div class="actions">
      <button
        disabled={busy ||
          !count ||
          !(completion.sources.length || completion.periodical_sources.length)}
        onclick={() => change(() => api.startCompletion(libraryId, filters, chosen))}
      >
        {$t(chosen ? 'completion_start_chosen' : 'completion_start_shown')} ({$countBooks(count)})
      </button>
    </div>

    <h3>{$t('completion_progress')}</h3>
    <p role="status">
      {completion.waiting
        ? $fill($t('completion_waiting'), { count: completion.waiting })
        : $t('completion_idle')}
    </p>
    {#if completion.waiting}
      <button disabled={busy} onclick={() => change(() => api.stopCompletion(libraryId))}>
        {$t('completion_stop')}
      </button>
    {/if}
    {#if completion.runs.length}
      <ul>
        {#each completion.runs as run (run.id)}
          <li>
            <strong>
              {$t(`completion_run_${run.kind}`)}, {date.format(new Date(run.started_at))}
            </strong>
            <span class="muted">
              {$fill($t('completion_run_counts'), {
                done: run.books - run.waiting,
                all: run.books,
                changed: run.changed,
              })}
            </span>
            {#if run.undoing}
              <span class="muted">{$t('completion_undoing')}</span>
            {:else if undoing === run.id}
              <p>{$fill($t('completion_undo_warning'), { count: run.undoable })}</p>
              <div class="actions">
                <button
                  class="danger"
                  disabled={busy}
                  onclick={() => change(() => api.undoRun(libraryId, run.id))}
                >
                  {$t('completion_undo')}
                </button>
                <button class="ghost" onclick={() => (undoing = '')}>{$t('cancel')}</button>
              </div>
            {:else if run.undoable}
              <button class="link" onclick={() => (undoing = run.id)}>
                {$t('completion_undo')}…
              </button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  {:else if !stale}
    <p class="muted">{$t('loading')}</p>
  {/if}
</Modal>

<style>
  .switch {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .switch input {
    width: auto;
  }
  h3 {
    margin: var(--space-5) 0 var(--space-2);
  }
  ul {
    margin: var(--space-3) 0 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: var(--space-2) 0;
    border-top: 1px solid var(--line-soft);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .link {
    padding: 0;
    border: none;
    background: none;
    color: var(--accent);
  }
</style>
