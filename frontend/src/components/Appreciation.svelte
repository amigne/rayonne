<script lang="ts">
  import { api, type Average, type MyRating, type RatingTarget, type Review } from '../lib/api';
  import { explain, t, locale } from '../lib/i18n';
  import RatingRow from './RatingRow.svelte';

  let { bookId, formats, onChanged }: { bookId: string; formats: string[]; onChanged: () => void } =
    $props();

  let mine = $state<MyRating[] | null>(null);
  let all = $state<{ averages: Average[]; reviews: Review[] } | null>(null);
  let error = $state('');

  const number = $derived(
    new Intl.NumberFormat($locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 }),
  );

  const targets = $derived<RatingTarget[]>([
    { criterion: 'overall' },
    { criterion: 'writing' },
    { criterion: 'content' },
    ...formats.map((format) => ({ criterion: 'ebook' as const, format })),
  ]);

  const rows = $derived(
    targets.map((target) => ({
      target,
      id: key(target),
      saved: mine?.find((a) => key(a) === key(target)),
      average: all?.averages.find((a) => key(a) === key(target)),
    })),
  );

  function key(a: RatingTarget): string {
    return `${a.criterion}:${a.format ?? ''}`;
  }

  function label(a: RatingTarget): string {
    return $t(`rate_${a.criterion}`) + (a.format ? ` ${a.format}` : '');
  }

  async function loadAll(): Promise<void> {
    all = await api.appreciations(id);
  }

  // The same one when only its record is read again: what is being typed stays.
  const id = $derived(bookId);
  $effect(() => {
    mine = null;
    Promise.all([api.myAppreciations(id).then((r) => (mine = r.appreciations)), loadAll()]).catch(
      (e) => (error = $explain(e)),
    );
  });
</script>

<div class="appreciation">
  <h3>{$t('your_rating')}</h3>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if mine}
    {#each rows as { target, id, saved } (id)}
      <RatingRow
        {bookId}
        {target}
        label={label(target)}
        initial={saved}
        onSaved={() => {
          onChanged();
          loadAll().catch(() => {});
        }}
      />
    {/each}
  {/if}

  {#if all}
    <h3>{$t('community')}</h3>
    <p class="muted hint">{$t('shared_only')}</p>
    {#if all.averages.length}
      <dl class="averages">
        {#each rows as { target, id, average } (id)}
          {#if average}
            <dt>{label(target)}</dt>
            <dd>
              {number.format(average.average)} / 5 <span class="muted">({average.count})</span>
            </dd>
          {/if}
        {/each}
      </dl>
      <ul class="reviews">
        {#each all.reviews.filter((r) => r.review) as r, i (i)}
          <li>
            <span class="rev-head">
              {'★'.repeat(r.rating)}<span class="muted">
                · {label(r)} · {r.user ?? $t('a_reader')}
              </span>
            </span>
            <p>{r.review}</p>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="muted">{$t('no_reviews')}</p>
    {/if}
  {/if}
</div>

<style>
  .averages {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--space-1) var(--space-4);
    margin: 0;
  }
  .hint {
    margin-top: 0;
    font-size: var(--text-sm);
  }
  dd {
    margin: 0;
  }
  .reviews p {
    margin: var(--space-1) 0 0;
    white-space: pre-line;
    overflow-wrap: anywhere;
  }
</style>
