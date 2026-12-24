<script lang="ts">
  import { api, type RatingTarget } from '../lib/api';
  import { t } from '../lib/i18n';

  // One criterion. Changes are saved as they are made.
  let {
    bookId,
    target,
    label,
    initial,
    initialReview,
    onSaved,
  }: {
    bookId: string;
    target: RatingTarget;
    label: string;
    initial: number;
    initialReview: string;
    onSaved: () => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let rating = $state(initial);
  // svelte-ignore state_referenced_locally
  let review = $state(initialReview);
  let status = $state('');
  let error = $state('');

  // Changes are sent in order: leaving the review by clicking a star makes two.
  let queue: Promise<void> = Promise.resolve();
  let last = 0;

  function save(next: number): void {
    rating = next;
    if (!next) review = '';
    status = '';
    error = '';
    const text = review;
    const mine = ++last;
    queue = queue.then(async () => {
      try {
        if (next) await api.setAppreciation(bookId, target, next, text);
        else await api.deleteAppreciation(bookId, target);
        if (mine === last) {
          status = $t('saved');
          onSaved();
        }
      } catch (e) {
        error = e instanceof Error ? e.message : $t('error_generic');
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
          class={s <= rating ? 'star on' : 'star'}
          aria-label={`${s} / 5`}
          aria-pressed={s === rating}
          onclick={() => save(s)}>★</button
        >
      {/each}
    </div>
    {#if rating}
      <button type="button" class="ghost clear" onclick={() => save(0)}>
        {$t('clear_rating')}
      </button>
    {/if}
    <span class="muted" role="status">{status}</span>
  </div>
  {#if rating}
    <textarea
      bind:value={review}
      onchange={() => save(rating)}
      placeholder={$t('review_ph')}
      aria-label={`${$t('review_ph')} — ${label}`}
      rows="2"
    ></textarea>
  {/if}
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</div>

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
</style>
