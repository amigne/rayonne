<script lang="ts">
  import { api } from '../lib/api';
  import { t } from '../lib/i18n';

  let { bookId }: { bookId: string } = $props();

  let rating = $state(0);
  let review = $state('');
  let agg = $state<any>(null);
  let status = $state('');
  let error = $state('');

  async function load(): Promise<void> {
    error = '';
    try {
      const mine = await api.myAppreciation(bookId);
      if (mine.appreciation) {
        rating = mine.appreciation.rating;
        review = mine.appreciation.review ?? '';
      }
      agg = await api.appreciations(bookId);
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  $effect(() => {
    load();
  });

  async function save(): Promise<void> {
    if (rating < 1) return;
    status = '';
    try {
      await api.setAppreciation(bookId, rating, review || undefined);
      status = $t('saved');
      agg = await api.appreciations(bookId);
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  const stars = [1, 2, 3, 4, 5];
</script>

<div class="appreciation">
  <h3>{$t('your_rating')}</h3>
  {#if error}<p class="error">{error}</p>{/if}
  <div class="stars" role="radiogroup" aria-label={$t('your_rating')}>
    {#each stars as s (s)}
      <button
        type="button"
        class={s <= rating ? 'star on' : 'star'}
        aria-label={`${s}`}
        onclick={() => (rating = s)}>★</button>
    {/each}
  </div>
  <textarea bind:value={review} placeholder={$t('review_ph')} rows="3"></textarea>
  <div class="row">
    <button onclick={save} disabled={rating < 1}>{$t('save')}</button>
    {#if status}<span class="muted">{status}</span>{/if}
  </div>

  {#if agg}
    <h3>{$t('community')}</h3>
    {#if agg.count > 0}
      <p class="muted">
        {$t('average')} : {agg.average?.toFixed(1)} / 5 ({agg.count})
      </p>
      <ul class="reviews">
        {#each agg.reviews as r (r.user + r.updated_at)}
          <li>
            <span class="rev-head">{'★'.repeat(r.rating)}<span class="muted"> · {r.user}</span></span>
            {#if r.review}<p>{r.review}</p>{/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="muted">{$t('no_reviews')}</p>
    {/if}
  {/if}
</div>
