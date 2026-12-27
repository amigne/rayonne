<script lang="ts">
  import { tick } from 'svelte';
  import { api, type AbsentBook, type Suggestion } from '../lib/api';
  import { browse } from '../lib/browse.svelte';
  import { cardTitle, issueLine, explain, locale, t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import TypeBadge from './TypeBadge.svelte';

  // Books that the user may like, each with the reason: those of all libraries,
  // then some that they lack.
  let {
    libraries,
    onOpen,
  }: {
    /** Names of the libraries, if there are several. */
    libraries: Map<string, string> | null;
    onOpen: (id: string) => void;
  } = $props();

  type Book = Suggestion | AbsentBook;

  let dismissed = $state.raw<Book | null>(null);
  let undo = $state<HTMLButtonElement>();
  let error = $state('');

  const found = $derived(browse.recommended);
  const number = $derived(new Intl.NumberFormat($locale, { maximumFractionDigits: 1 }));

  // Those of the last time stay on screen until the new ones are known.
  let latest = 0;
  export async function load(): Promise<void> {
    const request = ++latest;
    const answer = await api.recommendations().catch(() => null);
    if (!answer || request !== latest) return;
    browse.recommended = answer;
    if (answer.incomplete) void lookOutside();
  }

  // Sources answer slowly, and are not asked again until the next visit if they
  // are out of order.
  let looking = false;
  async function lookOutside(): Promise<void> {
    if (looking) return;
    looking = true;
    try {
      await api.findAbsent();
      looking = false;
    } catch {
      /* The other suggestions are there. */
    }
    const request = ++latest;
    const answer = await api.recommendations().catch(() => null);
    if (answer && request === latest) browse.recommended = answer;
  }
  $effect(() => void load());

  function link({ reason }: Book): string {
    if (reason.kind === 'tags') return `${reason.names.join(', ')}${$t('reason_tags')}`;
    return $t(`reason_${reason.kind}`);
  }

  async function dismiss(suggestion: Book): Promise<void> {
    error = '';
    try {
      await ('id' in suggestion ? api.dismiss(suggestion.id) : api.dismissAbsent(suggestion));
    } catch (e) {
      error = $explain(e);
      return;
    }
    dismissed = suggestion;
    await load();
    await tick();
    undo?.focus();
  }

  async function restore(suggestion: Book): Promise<void> {
    error = '';
    try {
      await ('id' in suggestion ? api.undismiss(suggestion.id) : api.undismissAbsent(suggestion));
      dismissed = null;
      await load();
    } catch (e) {
      error = $explain(e);
    }
  }

  const advice = $derived.by(() => {
    if (!found) return '';
    if (!found.rated) return 'advice_rate';
    if (!found.liked) return 'advice_like';
    if (!found.results.length && !found.absent.length) return 'advice_nothing';
    return found.liked < 3 ? 'advice_more' : '';
  });
</script>

{#snippet reason(s: Book)}
  <span class="reason">
    {link(s)}
    {$t('quote_open')}{s.because.title}{$t('quote_close')}{$t('reason_rated')}
    {number.format(s.because.rating)}/5
  </span>
{/snippet}

{#snippet cross(s: Book)}
  <button
    class="ghost dismiss"
    aria-label="{$t('dismiss')} {s.title}"
    title={$t('dismiss')}
    onclick={() => dismiss(s)}
  >
    ×
  </button>
{/snippet}

{#if found}
  <section aria-labelledby="for-you">
    <h3 class="section" id="for-you">{$t('for_you')}</h3>
    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <p class="muted" role="status">
      {#if dismissed}
        {$t('dismissed_before')}{dismissed.title}{$t('dismissed_after')}
        <button bind:this={undo} onclick={() => dismissed && restore(dismissed)}>
          {$t('undo')}
        </button>
      {/if}
    </p>
    {#if advice}<p class="muted">{$t(advice)}</p>{/if}
    {#if found.results.length}
      <ul>
        {#each found.results as s (s.id)}
          <li>
            <button class="card" onclick={() => onOpen(s.id)}>
              <span class="cover">
                <Cover
                  bookId={s.id}
                  hasCover={s.has_cover}
                  alt=""
                  title={$cardTitle(s)}
                  by={$issueLine(s)}
                />
              </span>
              <span class="text">
                <span class="title">{$cardTitle(s)}</span>
                {const line = $derived($issueLine(s))}
                {#if line}<span class="muted">{line}</span>{/if}
                <TypeBadge type={s.type} />
                {#if libraries}<span class="muted">{libraries.get(s.library_id)}</span>{/if}
                {@render reason(s)}
              </span>
            </button>
            {@render cross(s)}
          </li>
        {/each}
      </ul>
    {/if}
    {#if found.absent.length}
      <h4 id="absent">{$t('absent_title')}</h4>
      <ul aria-labelledby="absent">
        {#each found.absent as s (s.source + s.source_id)}
          <li>
            <div class="card absent">
              <span class="cover">
                <Cover
                  path="/recommendations/covers/{s.source}/{s.cover}"
                  hasCover={s.cover !== null}
                  alt=""
                />
                <span class="badge">{$t('absent')}</span>
              </span>
              <div class="text">
                <span class="title">{s.title}</span>
                {#if s.authors.length}<span class="muted">{s.authors.join(', ')}</span>{/if}
                {@render reason(s)}
                <p class="links">
                  {#each s.offers as { name, url } (name + url)}
                    <a
                      href={url}
                      target="_blank"
                      rel="noopener noreferrer"
                      aria-label="{name}{$t('absent_link')} {s.title}"
                    >
                      {name}
                    </a>
                  {/each}
                  {#if s.url}
                    <a
                      href={s.url}
                      target="_blank"
                      rel="noopener noreferrer"
                      aria-label="{$t('absent_page')}{$t('absent_about')} {s.title}"
                    >
                      {$t('absent_page')}
                    </a>
                  {/if}
                </p>
              </div>
            </div>
            {@render cross(s)}
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  p {
    margin: 0 0 var(--space-3);
  }
  p:empty {
    display: none;
  }
  ul {
    display: flex;
    gap: var(--space-3);
    margin: 0 0 var(--space-4);
    padding: var(--space-1) 0 var(--space-3);
    overflow-x: auto;
    list-style: none;
  }
  li {
    position: relative;
    display: flex;
    flex: none;
    width: min(20rem, 85%);
  }
  .card {
    display: flex;
    flex-direction: row;
    align-items: start;
    gap: var(--space-3);
    width: 100%;
    /* Leaves room for the button that dismisses. */
    padding-right: var(--space-7);
    text-align: left;
  }
  .cover {
    flex: none;
    width: 5rem;
  }
  .text {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .text > * {
    display: -webkit-box;
    overflow: hidden;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
  }
  h4 {
    margin: 0 0 var(--space-1);
    font-size: var(--text-base);
  }
  .absent {
    border-style: dashed;
    cursor: default;
  }
  .absent .cover {
    position: relative;
  }
  /* In colour, but faded. */
  .absent .cover > :global(.cover) {
    opacity: 0.5;
  }
  .badge {
    position: absolute;
    right: 0;
    bottom: 0;
    left: 0;
    padding: var(--space-0);
    background: var(--ink);
    color: var(--surface);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    text-align: center;
  }
  .text > .links {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1) var(--space-3);
    margin: 0;
  }
  .links a {
    padding: var(--space-1) 0;
    color: var(--accent);
  }
  .title {
    font-size: var(--text-base);
    font-weight: var(--weight-medium);
  }
  .text > .reason {
    -webkit-line-clamp: 5;
    line-clamp: 5;
  }
  .dismiss {
    position: absolute;
    top: 0;
    right: 0;
    min-width: 2.5rem;
    min-height: 2.5rem;
  }
</style>
