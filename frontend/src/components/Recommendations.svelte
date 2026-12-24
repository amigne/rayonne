<script lang="ts">
  import { tick } from 'svelte';
  import { api, type Suggestion } from '../lib/api';
  import { browse } from '../lib/browse.svelte';
  import { explain, locale, t } from '../lib/i18n';
  import Cover from './Cover.svelte';

  // Books of all libraries that the user may like, each with the reason.
  let {
    libraries,
    onOpen,
  }: {
    /** Names of the libraries, if there are several. */
    libraries: Map<string, string> | null;
    onOpen: (id: string) => void;
  } = $props();

  let dismissed = $state.raw<Suggestion | null>(null);
  let undo = $state<HTMLButtonElement>();
  let error = $state('');

  const found = $derived(browse.recommended);
  const number = $derived(new Intl.NumberFormat($locale, { maximumFractionDigits: 1 }));

  // Those of the last time stay on screen until the new ones are known.
  let latest = 0;
  export async function load(): Promise<void> {
    const request = ++latest;
    const answer = await api.recommendations().catch(() => null);
    if (answer && request === latest) browse.recommended = answer;
  }
  $effect(() => void load());

  function link({ reason }: Suggestion): string {
    if (reason.kind === 'tags') return `${reason.names.join(', ')}${$t('reason_tags')}`;
    return $t(`reason_${reason.kind}`);
  }

  async function dismiss(suggestion: Suggestion): Promise<void> {
    error = '';
    try {
      await api.dismiss(suggestion.id);
    } catch (e) {
      error = $explain(e);
      return;
    }
    dismissed = suggestion;
    await load();
    await tick();
    undo?.focus();
  }

  async function restore(suggestion: Suggestion): Promise<void> {
    error = '';
    try {
      await api.undismiss(suggestion.id);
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
    if (!found.results.length) return 'advice_nothing';
    return found.liked < 3 ? 'advice_more' : '';
  });
</script>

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
                <Cover bookId={s.id} hasCover={s.has_cover} alt="" />
              </span>
              <span class="text">
                <span class="title">{s.title}</span>
                {#if s.authors.length}<span class="muted">{s.authors.join(', ')}</span>{/if}
                {#if libraries}<span class="muted">{libraries.get(s.library_id)}</span>{/if}
                <span class="reason">
                  {link(s)}
                  {$t('quote_open')}{s.because.title}{$t('quote_close')}{$t('reason_rated')}
                  {number.format(s.because.rating)}/5
                </span>
              </span>
            </button>
            <button
              class="ghost dismiss"
              aria-label="{$t('dismiss')} {s.title}"
              title={$t('dismiss')}
              onclick={() => dismiss(s)}>×</button
            >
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
  .error {
    color: var(--danger);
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
    padding-right: 2.5rem;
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
  .title {
    font-size: var(--text-base);
    font-weight: 600;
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
