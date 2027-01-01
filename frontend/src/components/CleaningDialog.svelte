<script lang="ts">
  import { api, saveBlob, type CleanedFile, type CleaningState } from '../lib/api';
  import { decisionText, logText, merged, resultText } from '../lib/cleaning';
  import { explain, fileSize, fill, locale, shownTitle, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { repeat } from '../lib/repeat';
  import Modal from './Modal.svelte';

  let {
    libraryId,
    books,
    only,
    onClose,
    onOpen,
  }: {
    libraryId: string;
    /** Those to clean, instead of the whole library. */
    books?: string[];
    /** The one whose log is shown first. */
    only?: { id: string; title: string };
    onClose: () => void;
    /** Opens the page of a book, in the place of this window. */
    onOpen: (id: string) => void;
  } = $props();

  const KINDS = ['kept', 'removed', 'merged', 'images', 'epubs'];
  const COUNTS = ['cleaned', 'unchanged', 'kept', 'failed', 'given_up'] as const;

  let cleaning = $state.raw<CleaningState | null>(null);
  let files = $state.raw<CleanedFile[] | null>(null);
  let more = $state(false);
  let kind = $state('');
  /** The log of a simulation is shown, once there is one. */
  let simulated = $state(true);
  // svelte-ignore state_referenced_locally
  let book = $state(only);
  let busy = $state(false);
  let saving = $state(false);
  let error = $state('');
  const here = presence();
  /** Why what is on screen could not be refreshed, the last time. */
  let stale = $state('');

  const run = $derived(cleaning?.run);
  const running = $derived(!!run && !run.ended_at);
  /** When the simulation that is shown was started: the state is read again and again. */
  const foreseen = $derived(run?.simulation && simulated ? run.started_at : '');
  const simulation = $derived(!!foreseen);
  const filter = $derived({ kind, book: book?.id, simulation, foreseen });
  /** Texts of the last run: another one starts the log again. */
  const about = $derived(
    run?.simulation ? ('cleaning_simulation' as const) : ('cleaning' as const),
  );
  const date = $derived((text: string) =>
    new Date(text).toLocaleString($locale, { dateStyle: 'medium', timeStyle: 'short' }),
  );
  const start_label = $derived(only ? 'cleaning_book' : books ? 'cleaning_chosen' : 'cleaning_all');

  /** Reads the state, then what was added to the log. */
  async function follow(asked: typeof filter): Promise<void> {
    try {
      const state = await api.cleaning(libraryId);
      if (asked !== filter) return;
      cleaning = state;
      for (;;) {
        const after = files?.[0]?.number;
        const found = await api.cleaningLog(libraryId, { ...asked, after });
        if (asked !== filter) return;
        files = merged(files ?? [], found.files);
        if (!after) more = found.more;
        if (!after || !found.more) break;
      }
      stale = '';
    } catch (e) {
      if (asked === filter) stale = $explain(e);
    }
  }

  $effect(() => {
    const asked = filter;
    // A new simulation takes the place of the former one.
    void foreseen;
    files = null;
    more = false;
    return repeat(() => follow(asked), 3000);
  });

  async function change(what: () => Promise<unknown>): Promise<void> {
    busy = true;
    error = '';
    try {
      await what();
      cleaning = await api.cleaning(libraryId);
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate($t('cleaning'), error);
    }
    busy = false;
  }

  async function older(): Promise<void> {
    const asked = filter;
    try {
      const before = files?.at(-1)?.number;
      const found = await api.cleaningLog(libraryId, { ...asked, before });
      if (asked !== filter) return;
      files = merged(files ?? [], found.files);
      more = found.more;
    } catch (e) {
      error = $explain(e);
    }
  }

  async function whole(file: CleanedFile): Promise<void> {
    const asked = filter;
    try {
      const after = file.number - 1;
      const found = await api.cleaningLog(libraryId, {
        ...asked,
        book: file.book_id,
        after,
        whole: true,
      });
      if (asked !== filter) return;
      files = merged(files ?? [], found.files);
    } catch (e) {
      error = $explain(e);
    }
  }

  async function save(): Promise<void> {
    saving = true;
    const asked = filter;
    try {
      const parts: string[] = [];
      let before: number | undefined;
      let found;
      do {
        found = await api.cleaningLog(libraryId, { ...asked, before, whole: true });
        parts.push(...found.files.map((file) => $logText(file, asked.simulation)));
        before = found.files.at(-1)?.number;
      } while (found.more);
      const title = $t(asked.simulation ? 'cleaning_simulation_log' : 'cleaning_log');
      const text = `${title}\n\n${parts.join('\n\n')}\n`;
      saveBlob(new Blob([text], { type: 'text/plain' }), `${$t('cleaning_log_file')}.txt`);
    } catch (e) {
      error = $explain(e);
    }
    saving = false;
  }
</script>

<Modal title={$t('cleaning')} {onClose} {busy} wide>
  <p class="muted">{$t('cleaning_about')}</p>
  {#if error || stale}<p class="error" role="alert">{error || stale}</p>{/if}

  {#if cleaning}
    {#if cleaning.new}
      <p class="muted">{$fill($t('cleaning_new'), { count: cleaning.new })}</p>
    {/if}
    {#if run}
      {const looked = $derived(run.files - run.waiting - run.given_up)}
      <section class="run">
        <h3 role="status">
          {$t(`${about}_${running ? 'running' : run.stopped ? 'stopped' : 'done'}`)}
        </h3>
        <p class="muted">
          {#if run.started_by}
            {$fill($t('cleaning_started_by'), {
              name: run.started_by,
              date: date(run.started_at),
            })}
          {:else}
            {$fill($t('cleaning_started'), { date: date(run.started_at) })}
          {/if}
        </p>
        <label class="bar">
          <span>{$t('cleaning_files')}</span>
          <span class="muted">{$fill('{looked} / {all}', { looked, all: run.files })}</span>
          <progress value={looked} max={run.files || 1}></progress>
        </label>
        <dl>
          {#each COUNTS.filter((name) => run[name]) as name (name)}
            <div>
              <dt>
                {$t(
                  run.simulation && name === 'cleaned'
                    ? 'cleaning_simulation_cleaned'
                    : `cleaning_count_${name}`,
                )}
              </dt>
              <dd>{$fill('{count}', { count: run[name] })}</dd>
            </div>
          {/each}
          <div>
            <dt>{$t(`${about}_saved`)}</dt>
            <dd>{$fileSize(run.saved)}</dd>
          </div>
        </dl>
      </section>
    {/if}
    <div class="actions">
      {#if running}
        <button disabled={busy} onclick={() => change(() => api.stopCleaning(libraryId))}>
          {$t(`${about}_stop`)}
        </button>
      {:else}
        <button
          disabled={busy || books?.length === 0}
          onclick={() => {
            simulated = true;
            void change(() => api.startCleaning(libraryId, books, true));
          }}
        >
          {$t('cleaning_simulate')}
        </button>
        <button
          class="primary"
          disabled={busy || books?.length === 0}
          onclick={() => change(() => api.startCleaning(libraryId, books))}
        >
          {$t(start_label)}
        </button>
      {/if}
    </div>
    {#if !running}<p class="muted">{$t('cleaning_simulate_hint')}</p>{/if}

    <h3>{$t(simulation ? 'cleaning_simulation_log' : 'cleaning_log')}</h3>
    <div class="filters">
      {#if run?.simulation}
        <label>
          {$t('cleaning_shown')}
          <select bind:value={simulated}>
            <option value={true}>{$t('cleaning_simulation_log')}</option>
            <option value={false}>{$t('cleaning_log')}</option>
          </select>
        </label>
      {/if}
      <label>
        {$t('cleaning_kind')}
        <select bind:value={kind}>
          <option value="">{$t('cleaning_kind_all')}</option>
          {#each KINDS as name (name)}
            <option value={name}>{$t(`cleaning_kind_${name}`)}</option>
          {/each}
        </select>
      </label>
      {#if book}
        <p>
          {$t('cleaning_only_book')}{$t('colon')} <strong>{book.title}</strong>
          <button class="link" onclick={() => (book = undefined)}>
            {$t('cleaning_every_book')}
          </button>
        </p>
      {/if}
    </div>
    {#if files?.length}
      <ul class="log">
        {#each files as file (`${file.book_id} ${file.format}`)}
          {const title = $derived($shownTitle(file))}
          <li>
            <p class="head">
              {#if book}
                <strong>{title}</strong>
              {:else}
                <button class="link" onclick={() => (book = { id: file.book_id, title })}>
                  {title}
                </button>
              {/if}
              <span class="muted">{file.format} · {date(file.at)}</span>
            </p>
            <p>{$resultText(file, simulation)}</p>
            {#if file.decisions.length}
              <ul>
                {#each file.decisions as decision, i (i)}
                  <li>
                    <span class="name">{decision.file}</span>
                    <span class="muted">{$decisionText(decision)}</span>
                    {#if decision.book}
                      {const id = $derived(decision.book)}
                      <button
                        class="link"
                        aria-label="{$t('cleaning_open')}{$t('colon')} {decision.to}"
                        onclick={() => onOpen(id)}
                      >
                        {$t('cleaning_open')}
                      </button>
                    {/if}
                  </li>
                {/each}
              </ul>
            {/if}
            {#if file.hidden}
              <button class="link" onclick={() => whole(file)}>
                {$fill($t('cleaning_whole'), { count: file.hidden })}
              </button>
            {/if}
            {#if file.left_out}
              <p class="muted">{$fill($t('cleaning_left_out'), { count: file.left_out })}</p>
            {/if}
          </li>
        {/each}
      </ul>
      <div class="actions">
        {#if more}<button class="ghost" onclick={older}>{$t('show_more')}</button>{/if}
        <button class="ghost" disabled={saving} onclick={save}>{$t('cleaning_download')}</button>
      </div>
    {:else}
      <p class="muted">{$t(files ? 'cleaning_log_empty' : 'loading')}</p>
    {/if}
  {:else if !stale}
    <p class="muted">{$t('loading')}</p>
  {/if}
</Modal>

<style>
  h3 {
    margin: var(--space-4) 0 var(--space-2);
    font-size: var(--text-base);
  }
  .run p {
    margin: 0 0 var(--space-3);
  }
  .bar {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: var(--space-1) var(--space-3);
  }
  progress {
    grid-column: 1 / -1;
    width: 100%;
    accent-color: var(--accent);
  }
  dl {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-4);
    margin: var(--space-3) 0;
  }
  dl div {
    display: flex;
    gap: var(--space-2);
  }
  dt {
    color: var(--muted);
  }
  dd {
    margin: 0;
    font-weight: var(--weight-medium);
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--space-2) var(--space-4);
  }
  .filters p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  .log {
    max-height: 24rem;
    margin-top: var(--space-3);
    overflow-y: auto;
  }
  .log > li {
    padding: var(--space-3) 0;
    border-top: 1px solid var(--line);
    font-size: var(--text-sm);
  }
  .log p {
    margin: 0 0 var(--space-1);
  }
  .log ul {
    padding-left: var(--space-3);
    border-left: 2px solid var(--line);
  }
  .log ul li {
    padding: var(--space-1) 0;
    overflow-wrap: anywhere;
  }
  .name {
    font-family: monospace;
  }
  .link {
    position: relative;
    padding: var(--space-1) 0;
    border: none;
    background: none;
    color: var(--accent);
    font-size: var(--text-sm);
    font-weight: var(--weight-medium);
  }
  .link:hover:not(:disabled) {
    background: none;
    text-decoration: underline;
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 0 var(--space-3);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-4);
  }
</style>
