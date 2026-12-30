<script lang="ts">
  import { onMount } from 'svelte';
  import { api, type Batch, type BatchEstimate, type BatchRequest } from '../lib/api';
  import { countBooks, explain, fill, locale, t } from '../lib/i18n';
  import { repeat } from '../lib/repeat';
  import Modal from './Modal.svelte';
  import SourceChoice, { answerLanguage, preferredLanguage } from './SourceChoice.svelte';

  // Asks sources about many books, and follows how it goes.
  let {
    libraryId,
    filters,
    chosen,
    onReview,
    onClose,
  }: {
    libraryId: string;
    /** Those that choose the books on screen. */
    filters: [string, string][];
    /** The books chosen one by one, if any. */
    chosen: string[] | null;
    onReview: () => void;
    onClose: () => void;
  } = $props();

  const LACKING = [
    'authors',
    'comments',
    'cover',
    'isbn',
    'languages',
    'pubdate',
    'publisher',
    'tags',
  ];
  const LABELS: Record<string, string> = { cover: 'src_cover', isbn: 'isbn', pubdate: 'published' };

  type Answer = Awaited<ReturnType<typeof api.batches>>;
  let info = $state.raw<Answer | null>(null);
  let language = $state(preferredLanguage(undefined, $locale));
  let asked = $state<string[]>([]);
  let lacking = $state('');
  let estimate = $state.raw<BatchEstimate | null>(null);
  let discarding = $state('');
  let busy = $state(false);
  let error = $state('');
  /** Why what is on screen could not be refreshed, the last time. */
  let stale = $state('');
  /** Why there is no estimate. */
  let unknown = $state('');

  const shown = $derived(
    info?.batches.filter((b, i) => b.waiting || b.ready || b.failed || (i === 0 && b.books)) ?? [],
  );
  const working = $derived(shown.some((b) => b.waiting));

  async function load(): Promise<void> {
    try {
      const first = !info;
      info = await api.batches(libraryId);
      if (first) asked = info.sources.map((s) => s.id);
      stale = '';
    } catch (e) {
      stale = $explain(e);
    }
  }
  onMount(load);
  $effect(() => {
    if (!working) return;
    return repeat(load, 3000);
  });

  const request = $derived<BatchRequest>({
    sources: asked,
    language,
    ...(lacking && { lacking }),
    ...(chosen && { books: chosen }),
  });

  let latest = 0;
  async function look(what: BatchRequest): Promise<void> {
    const number = ++latest;
    let failed = '';
    const answer = await api.estimateBatch(libraryId, filters, what).catch((e) => {
      failed = $explain(e);
      return null;
    });
    if (number === latest) [estimate, unknown] = [answer, failed];
  }
  // Books leave the count once they wait for a review.
  const waiting = $derived(shown.map((b) => b.id + b.waiting + b.ready).join());
  $effect(() => {
    void waiting;
    if (!asked.length) {
      latest += 1;
      estimate = null;
      return;
    }
    const what = request;
    const timer = setTimeout(() => look(what), 200);
    return () => clearTimeout(timer);
  });

  async function act(action: () => Promise<unknown>): Promise<void> {
    busy = true;
    error = '';
    try {
      await action();
      discarding = '';
      await load();
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }

  function start(e: Event): void {
    e.preventDefault();
    if (busy || !estimate?.books) return;
    answerLanguage(language);
    void act(() => api.startBatch(libraryId, filters, request));
  }

  const number = $derived(new Intl.NumberFormat($locale));
  const money = $derived(
    new Intl.NumberFormat($locale, {
      style: 'currency',
      currency: 'USD',
      maximumSignificantDigits: 2,
    }),
  );
  const when = $derived(
    new Intl.DateTimeFormat($locale, { dateStyle: 'medium', timeStyle: 'short' }),
  );

  /** "3 000 jetons, environ 0,03 $US" */
  function cost(tokens: number, dollars: number | null): string {
    const price =
      dollars === null ? $t('batch_no_price') : `${$t('batch_about')} ${money.format(dollars)}`;
    return `${number.format(tokens)} ${$t('batch_tokens')}, ${price}`;
  }

  function comicsTime(books: number, inADay: number): string {
    const hours = Math.ceil((books * 24) / inADay);
    return hours <= 48
      ? $fill($t('comics_time_hours'), { count: hours })
      : $fill($t('comics_time_days'), { count: Math.ceil(hours / 24) });
  }

  function counts(b: Batch): string {
    const reviewed = b.books - b.waiting - b.ready - b.failed - b.nothing;
    const parts: [string, number][] = [
      ['batch_ready', b.ready],
      ['batch_reviewed', Math.max(0, reviewed)],
      ['batch_nothing', b.nothing],
      ['batch_failed', b.failed],
    ];
    return parts
      .filter(([, n]) => n)
      .map(([label, n]) => `${$t(label)} ${number.format(n)}`)
      .join(' · ');
  }

  function names(b: Batch): string {
    const name = (id: string) =>
      id === 'ai' ? b.model : (info?.sources.find((s) => s.id === id)?.name ?? id);
    return b.sources.map(name).join(', ');
  }
</script>

<Modal title={$t('batch_title')} {onClose} {busy} wide>
  {#if error || stale || unknown}
    <p class="error" role="alert">{error || stale || unknown}</p>
  {/if}
  {#if info}
    {#if info.ready}
      <button class="primary review" onclick={onReview}>
        {$t('batch_review')} ({number.format(info.ready)})
      </button>
    {/if}

    {#each shown as b (b.id)}
      <section aria-label={when.format(new Date(b.created_at))}>
        <label class="bar">
          <span>
            {when.format(new Date(b.created_at))}{b.started_by ? `, ${b.started_by}` : ''}
            <span class="muted">({names(b)})</span>
          </span>
          <span class="muted">
            {number.format(b.books - b.waiting)} / {number.format(b.books)}
          </span>
          <progress value={b.books ? b.books - b.waiting : 1} max={b.books || 1}></progress>
        </label>
        <p class="muted">
          {counts(b)}{b.stopped ? ` · ${$t('batch_stopped')}` : ''}
          {#if b.tokens}<br />{$t('batch_spent')} {cost(b.tokens, b.dollars)}{/if}
        </p>
        {#if b.problem && b.waiting}
          <p class="error">{$t('batch_waits')} {$t(`batch_problem_${b.problem}`)}</p>
        {/if}
        {#if discarding === b.id}
          <p class="error">{$t('batch_discard_warning')}</p>
        {/if}
        <div class="actions">
          {#if discarding === b.id}
            <button class="ghost" disabled={busy} onclick={() => (discarding = '')}>
              {$t('cancel')}
            </button>
            <button disabled={busy} onclick={() => act(() => api.discardBatch(b.id))}>
              {$t('batch_discard')}
            </button>
          {:else}
            {#if b.waiting}
              <button disabled={busy} onclick={() => act(() => api.stopBatch(b.id))}>
                {$t('batch_stop')}
              </button>
            {/if}
            {#if b.failed || (b.problem && b.waiting)}
              <button disabled={busy} onclick={() => act(() => api.retryBatch(b.id))}>
                {$t('batch_retry')}
              </button>
            {/if}
            {#if !b.waiting && (b.ready || b.failed)}
              <button class="ghost" disabled={busy} onclick={() => (discarding = b.id)}>
                {$t('batch_discard')}…
              </button>
            {/if}
          {/if}
        </div>
      </section>
    {/each}

    {#if info.sources.length}
      <form onsubmit={start}>
        <h3>{$t(chosen ? 'batch_new_chosen' : 'batch_new_shown')}</h3>
        <label class="lacking">
          {$t('batch_lacking')}
          <select bind:value={lacking} disabled={busy}>
            <option value="">{$t('batch_all')}</option>
            {#each LACKING as field (field)}
              <option value={field}>{$t(LABELS[field] ?? field)}</option>
            {/each}
          </select>
        </label>
        <div class="choice">
          <SourceChoice sources={info.sources} bind:asked bind:language disabled={busy} />
        </div>
        <p class="muted note">
          {$t('batch_missing_only')}
          {$t('src_sent')}
          {#if asked.includes('ai')}{$t('src_sent_ai')}{/if}
        </p>
        <div class="estimate" role="status">
          {#if estimate}
            <strong>{$countBooks(estimate.books)}</strong>
            {#if estimate.queued}
              <span>({$t('batch_queued')} {number.format(estimate.queued)})</span>
            {/if}
            {#if estimate.books > estimate.max}
              <p class="error">{$fill($t('rejected_batch_too_big'), { max: estimate.max })}</p>
            {:else if estimate.books && estimate.cost}
              <p>
                {$t('batch_cost')}
                {cost(estimate.cost.tokens, estimate.cost.dollars)}.
                <span class="muted">
                  {$t(estimate.cost.measured ? 'batch_measured' : 'batch_rough')}
                </span>
              </p>
              {#if estimate.cost.left !== null && estimate.cost.left < estimate.cost.tokens}
                <p class="error">
                  {$t('batch_over_limit')}
                  {number.format(estimate.cost.left)}.
                </p>
              {/if}
            {:else if estimate.books}
              <p>{$t('batch_free')}</p>
            {/if}
            {#if estimate.comics?.books}
              <p>
                {comicsTime(estimate.comics.books, estimate.comics.in_a_day)}
                <span class="muted">{$t('comics_wait')}</span>
              </p>
            {/if}
          {/if}
        </div>
        <button
          type="submit"
          disabled={busy || !estimate?.books || estimate.books > estimate.max || !asked.length}
        >
          {$t('batch_start')}
        </button>
      </form>
    {:else}
      <p class="muted">{$t('batch_no_source')}</p>
    {/if}
  {:else if !stale}
    <p class="muted">{$t('loading')}</p>
  {/if}
</Modal>

<style>
  section {
    margin-top: var(--space-4);
    padding-bottom: var(--space-3);
    border-bottom: 1px solid var(--line);
  }
  p {
    margin: var(--space-1) 0;
  }
  .bar {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: var(--space-1) var(--space-3);
    overflow-wrap: anywhere;
  }
  progress {
    grid-column: 1 / -1;
    width: 100%;
    accent-color: var(--accent);
  }
  section p,
  .note {
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  form {
    display: flex;
    flex-direction: column;
    align-items: start;
    gap: var(--space-3);
  }
  h3 {
    margin: var(--space-4) 0 0;
    font-size: var(--text-base);
  }
  .choice {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-3);
    width: 100%;
  }
  .lacking {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .error {
    overflow-wrap: anywhere;
  }
</style>
