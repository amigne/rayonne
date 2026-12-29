<script lang="ts">
  import { api, type RatingTarget } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import { notices } from '../lib/notices.svelte';
  import { holdPage } from '../lib/unsaved.svelte';
  import Question from './Question.svelte';

  interface Value {
    rating: number;
    review: string | null;
    shared: boolean;
  }

  // One criterion. Changes are saved as they are made.
  let {
    bookId,
    target,
    label,
    initial,
    onSaved,
  }: {
    bookId: string;
    target: RatingTarget;
    label: string;
    initial?: Value;
    onSaved: () => void;
  } = $props();

  const none: Value = { rating: 0, review: '', shared: false };
  // svelte-ignore state_referenced_locally
  let saved: Value = {
    rating: initial?.rating ?? 0,
    review: initial?.review ?? '',
    shared: initial?.shared ?? false,
  };
  let value = $state<Value>({ ...saved });
  let status = $state('');
  let clearing = $state(false);
  let error = $state('');

  // Changes are sent in order: leaving the review by clicking a star makes two.
  let queue: Promise<void> = Promise.resolve();
  let last = 0;
  // Someone can open another book in the meantime.
  // svelte-ignore state_referenced_locally
  const [book, what] = [bookId, target];
  /** The review of the last request. */
  let sent = $state(saved.review);
  let gone = false;
  $effect(() => () => {
    gone = true;
    // Closing the record while it is typed tells nothing to the field.
    if (isTyped()) save();
  });
  const isTyped = (): boolean => !!value.rating && (value.review ?? '') !== (sent ?? '');
  holdPage(() => isTyped() && 'changes');

  function save(change: Partial<Value> = {}): void {
    value = { ...value, ...change };
    const next = { ...value };
    status = '';
    error = '';
    const mine = ++last;
    sent = next.review;
    queue = queue.then(async () => {
      try {
        if (next.rating) await api.setAppreciation(book, what, next);
        else await api.deleteAppreciation(book, what);
        saved = next;
        if (mine === last) {
          status = $t('saved');
          error = '';
          onSaved();
        }
      } catch (e) {
        // The next request has all of this one.
        if (mine !== last) return;
        error = $explain(e);
        sent = saved.review;
        if (gone) {
          const written = next.review ? ` «\u00a0${next.review}\u00a0»` : '';
          notices.add({ text: `${$t('review_not_saved')} ${error}${written}`, error: true });
        }
        // Never show as private what is still shared. Keep the text typed.
        value = { ...saved, review: value.review || saved.review };
      }
    });
  }
</script>

<div class="rating">
  <div class="line">
    <span class="label">{label}</span>
    <div class="stars" role="group" aria-label={label}>
      {#each [1, 2, 3, 4, 5] as s (s)}
        <button
          type="button"
          class={s <= value.rating ? 'star on' : 'star'}
          aria-label={`${s} / 5`}
          aria-pressed={s === value.rating}
          onclick={() => save({ rating: s })}
        >
          ★
        </button>
      {/each}
    </div>
    {#if value.rating}
      <button
        type="button"
        class="ghost clear"
        onclick={() => (value.review?.trim() ? (clearing = true) : save(none))}
      >
        {$t('clear_rating')}
      </button>
    {/if}
    <span class="muted" role="status">{status}</span>
  </div>
  {#if value.rating}
    <textarea
      bind:value={value.review}
      onchange={() => save()}
      placeholder={$t('review_ph')}
      aria-label={`${$t('review_ph')} — ${label}`}
      rows="2"></textarea>
    <label class="share">
      <input
        type="checkbox"
        checked={value.shared}
        onchange={(e) => save({ shared: e.currentTarget.checked })}
      />
      {$t('share')}
    </label>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

{#if clearing}
  <Question
    title={$t('review_delete')}
    action={$t('delete')}
    onYes={() => save(none)}
    onClose={() => (clearing = false)}
  >
    {$t('review_delete_hint')}
  </Question>
{/if}

<style>
  .rating {
    margin-bottom: var(--space-3);
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-3);
  }
  .label {
    min-width: 11rem;
  }
  .stars {
    margin: 0;
  }
  .clear {
    padding: var(--space-1) var(--space-2);
    font-size: var(--text-sm);
  }
  textarea {
    margin-top: var(--space-2);
  }
  .share {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    width: fit-content;
    font-size: var(--text-sm);
  }
</style>
