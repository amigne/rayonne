<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { api, ApiError, type BookRecord } from '../lib/api';
  import { coverReplaced } from '../lib/books.svelte';
  import { explain, t } from '../lib/i18n';
  import { tellLate } from '../lib/late';
  import Modal from './Modal.svelte';
  import ProposalReview, { type AskedSource, type State } from './ProposalReview.svelte';

  // Goes through the books that a batch found something for, one after the other.
  let { libraryId, onClose }: { libraryId: string; onClose: () => void } = $props();

  type Current = { book: BookRecord; sources: AskedSource[]; states: Record<string, State> };

  let queue = $state.raw<{ id: string; title: string }[] | null>(null);
  let current = $state.raw<Current | null>(null);
  let done = $state(0);
  let busy = $state(false);
  let saving = $state(false);
  let error = $state('');
  /** Books left for another time. */
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- it does not change what is shown
  const later = new Set<string>();
  let top = $state<HTMLElement>();
  let gone = false;

  onMount(() => {
    void next();
    return () => (gone = true);
  });

  /** Shows the first book of the queue, once those before are out of it. */
  async function next(): Promise<void> {
    busy = true;
    error = '';
    try {
      current = null;
      while (!current && !gone) {
        if (!queue?.length) {
          const { books } = await api.reviewQueue(libraryId);
          queue = books.filter((b) => !later.has(b.id));
          if (!queue.length) break;
        }
        try {
          current = await load(queue[0].id);
          // Someone may have completed it, or reviewed it, in the meantime.
          if (!current) await leave(true);
        } catch (e) {
          if (!isAbsent(e)) throw e;
          forget();
        }
      }
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
    await tick();
    top?.scrollIntoView({ block: 'nearest' });
    top?.focus();
  }

  async function load(id: string): Promise<Current | null> {
    // Not in advance: what was just accepted changes how names are written.
    const [book, kept] = await Promise.all([api.book(id), api.keptProposals(id)]);
    const answers = Object.entries(kept.answers);
    const useful = answers.some(
      ([, a]) => !a.error && (a.cover || Object.keys(a.proposals).length),
    );
    if (!useful) return null;
    const name = (source: string) =>
      source === 'ai'
        ? (kept.model ?? '')
        : (book.sources.find((s) => s.id === source)?.name ?? source);
    return {
      book,
      sources: answers.map(([id]) => ({ id, name: name(id) })),
      states: Object.fromEntries(
        answers.map(([id, answer]) => [
          id,
          answer.error
            ? { asking: false, error: $t(`rejected_${answer.error}`) }
            : { asking: false, answer },
        ]),
      ),
    };
  }

  /** It was deleted, or is in a library that this person no longer has. */
  const isAbsent = (e: unknown): boolean => e instanceof ApiError && e.code === 'book_not_found';
  /** Goes on without the first book of the queue, which is no longer there. */
  function forget(): void {
    later.add(queue![0].id);
    queue = queue!.slice(1);
  }

  /** Takes the first book out of the queue, for good or not. */
  async function leave(reviewed: boolean): Promise<void> {
    const [first, ...rest] = queue!;
    if (reviewed) await api.reviewed(first.id);
    else later.add(first.id);
    queue = rest;
  }

  async function finish(reviewed: boolean): Promise<void> {
    if (busy) return;
    busy = true;
    try {
      await leave(reviewed).catch((e: unknown) => {
        if (!isAbsent(e)) throw e;
        forget();
      });
      done += 1;
    } catch (e) {
      error = $explain(e);
      if (gone) tellLate($t('review_title'), error);
      busy = false;
      return;
    }
    await next();
  }
</script>

<Modal title={$t('review_title')} {onClose} busy={saving} wide>
  <div bind:this={top} tabindex="-1">
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    {#if current && queue}
      {const book = $derived(current.book)}
      <header>
        <h3>{book.title}</h3>
        <p class="muted">
          {[book.authors.join(', '), book.series].filter(Boolean).join(' · ')}
        </p>
        <p class="muted" role="status">{done + 1} / {done + queue.length}</p>
      </header>
      {#key book.id}
        <ProposalReview
          {book}
          sources={current.sources}
          states={current.states}
          saveLabel={$t('review_save')}
          bind:saving
          blocked={busy}
          onSaved={() => {
            coverReplaced(book.id);
            void finish(true);
          }}
        >
          {#snippet actions()}
            <button
              type="button"
              class="ghost"
              disabled={busy || saving}
              onclick={() => finish(false)}
            >
              {$t('review_later')}
            </button>
            <button type="button" disabled={busy || saving} onclick={() => finish(true)}>
              {$t('review_refuse')}
            </button>
          {/snippet}
        </ProposalReview>
      {/key}
    {:else if busy}
      <p class="muted">{$t('loading')}</p>
    {:else if !error}
      <p>{$t(later.size ? 'review_later_left' : 'review_done')}</p>
    {/if}
  </div>
</Modal>

<style>
  div {
    outline: none;
  }
  header {
    overflow-wrap: anywhere;
  }
  h3,
  p {
    margin: 0;
  }
</style>
