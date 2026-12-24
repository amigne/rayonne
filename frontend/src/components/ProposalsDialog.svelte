<script lang="ts">
  import { api, type Proposals } from '../lib/api';
  import { explain, languageName, locale, t } from '../lib/i18n';
  import ListInput from './ListInput.svelte';
  import Modal from './Modal.svelte';

  let { book, onClose, onSaved }: { book: any; onClose: () => void; onSaved: () => void } =
    $props();

  // The dialog works on the book as it was when it opened.
  // svelte-ignore state_referenced_locally
  const original = book;

  const LANGUAGES =
    'ar bg ca cs da de el en es et eu fi fr ga gl he hi hr hu id is it ja ko lt lv nb nl pl pt ro ru sk sl sr sv ta th tr uk vi zh'.split(
      ' ',
    );
  const KEY = 'rayonne_summary_language';

  const bookLanguage: string | undefined = original.languages[0];
  const languages = $derived(
    LANGUAGES.map((code) => ({ code, name: languageName(code, $locale) })).sort((a, b) =>
      a.name.localeCompare(b.name, $locale),
    ),
  );

  /** A code, or "book" for the language of each book. */
  function preferred(): string {
    const kept = localStorage.getItem(KEY) ?? '';
    return (kept === 'book' && bookLanguage) || LANGUAGES.includes(kept) ? kept : $locale;
  }

  let language = $state(preferred());
  let answer = $state<{ model: string; proposals: Proposals } | null>(null);
  let form = $state<Required<Proposals>>(editable({}));
  let accepted = $state<Partial<Record<keyof Proposals, boolean>>>({});
  let asking = $state(false);
  let saving = $state(false);
  let error = $state('');
  let lists: ListInput[] = $state([]);

  const count = $derived(Object.values(accepted).filter(Boolean).length);

  function editable(p: Proposals): Required<Proposals> {
    return {
      comments: p.comments ?? '',
      tags: p.tags ?? [],
      series: p.series ?? '',
      series_index: p.series_index ?? 1,
      publisher: p.publisher ?? '',
      pubdate: p.pubdate ?? '',
      languages: p.languages ?? [],
      isbn: p.isbn ?? '',
    };
  }

  async function ask(e: Event): Promise<void> {
    e.preventDefault();
    if (asking) return;
    asking = true;
    error = '';
    answer = null;
    accepted = {};
    localStorage.setItem(KEY, language);
    try {
      const code = language === 'book' ? bookLanguage! : language;
      const found = await api.proposals(original.id, code);
      form = editable(found.proposals);
      answer = found;
    } catch (err) {
      error = $explain(err);
    }
    asking = false;
  }

  /** What was accepted, in the way that an edit of the book takes it. */
  function changes(): Record<string, unknown> {
    const now = $state.snapshot(form);
    const out: Record<string, unknown> = {};
    if (accepted.comments) out.comments = now.comments;
    if (accepted.tags) out.tags = [...new Set([...original.tags, ...now.tags])];
    if (accepted.series) {
      out.series = now.series;
      out.series_index = now.series_index ?? 1;
    }
    if (accepted.publisher) out.publisher = now.publisher;
    if (accepted.pubdate) out.pubdate = now.pubdate;
    if (accepted.languages) out.languages = now.languages;
    if (accepted.isbn) {
      const others = original.identifiers.filter((i: any) => i.type.toLowerCase() !== 'isbn');
      const isbn = now.isbn.trim();
      out.identifiers = isbn ? [...others, { type: 'isbn', val: isbn }] : others;
    }
    return out;
  }

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    lists.forEach((l) => l?.commit());
    if (saving || !count) return;
    saving = true;
    error = '';
    try {
      await api.editBook(original.id, changes());
      onSaved();
    } catch (err) {
      error = $explain(err);
    }
    saving = false;
  }

  function suggestTags(text: string): Promise<string[]> {
    return api.suggestions([original.library_id], 'tags', text).then((r) => r.values);
  }
</script>

{#snippet field(name: keyof Proposals, label: string, current: string, input: import('svelte').Snippet)}
  <li class={{ accepted: accepted[name] }}>
    <label class="accept">
      <input type="checkbox" bind:checked={accepted[name]} />
      <strong>{label}</strong>
    </label>
    <p class="current"><span>{$t('ai_current')}</span> {current || $t('ai_empty')}</p>
    <!-- Whoever corrects a value wants to keep it. -->
    <div class="proposed" oninput={() => (accepted[name] = true)}>{@render input()}</div>
  </li>
{/snippet}

<Modal title={$t('ai_complete')} {onClose} wide>
  <form class="ask" onsubmit={ask}>
    <label>
      {$t('ai_language')}
      <select bind:value={language}>
        {#if bookLanguage}
          <option value="book">
            {$t('ai_book_language')} ({languageName(bookLanguage, $locale)})
          </option>
        {/if}
        {#each languages as { code, name } (code)}<option value={code}>{name}</option>{/each}
      </select>
    </label>
    <button type="submit" class={{ ghost: answer }} disabled={asking || saving}>
      {answer ? $t('ai_ask_again') : $t('ai_ask')}
    </button>
    <p class="note">{$t('ai_sent_to').replace('{server}', original.ai)}</p>
  </form>

  <p class="status" role="status">
    {#if asking}{$t('ai_asking')}
    {:else if answer && !Object.keys(answer.proposals).length}{$t('ai_nothing')}
    {:else if answer}{$t('ai_review').replace('{model}', answer.model)}{/if}
  </p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  {#if answer && Object.keys(answer.proposals).length}
    {const p = $derived(answer.proposals)}
    <form onsubmit={save}>
      <ul>
        {#if p.comments}
          {#snippet input()}
            <textarea rows="5" bind:value={form.comments} aria-label={$t('comments')}></textarea>
          {/snippet}
          {@render field('comments', $t('comments'), original.comments ?? '', input)}
        {/if}
        {#if p.tags}
          {#snippet input()}
            <ListInput
              bind:this={lists[0]}
              label={$t('ai_new_tags')}
              bind:values={() => form.tags, (v) => ((form.tags = v), (accepted.tags = true))}
              suggest={suggestTags}
            />
          {/snippet}
          {@render field('tags', $t('tags'), original.tags.join(', '), input)}
        {/if}
        {#if p.series}
          {#snippet input()}
            <div class="series">
              <input bind:value={form.series} aria-label={$t('series')} />
              <input
                type="number"
                step="any"
                bind:value={form.series_index}
                aria-label={$t('series_index')}
              />
            </div>
          {/snippet}
          {@render field('series', $t('series'), original.series ?? '', input)}
        {/if}
        {#if p.publisher}
          {#snippet input()}
            <input bind:value={form.publisher} aria-label={$t('publisher')} />
          {/snippet}
          {@render field('publisher', $t('publisher'), original.publisher ?? '', input)}
        {/if}
        {#if p.pubdate}
          {#snippet input()}
            <input type="date" bind:value={form.pubdate} aria-label={$t('published')} />
          {/snippet}
          {@render field('pubdate', $t('published'), (original.pubdate ?? '').slice(0, 10), input)}
        {/if}
        {#if p.languages}
          {#snippet input()}
            <ListInput
              bind:this={lists[1]}
              label={form.languages.map((code) => languageName(code, $locale)).join(', ')}
              bind:values={
                () => form.languages, (v) => ((form.languages = v), (accepted.languages = true))
              }
            />
          {/snippet}
          {@render field('languages', $t('languages'), original.languages.join(', '), input)}
        {/if}
        {#if p.isbn}
          {#snippet input()}
            <input bind:value={form.isbn} aria-label="ISBN" />
          {/snippet}
          {@render field('isbn', 'ISBN', original.isbn ?? '', input)}
        {/if}
      </ul>
      <div class="actions">
        <button type="button" class="ghost" onclick={onClose}>{$t('cancel')}</button>
        <button type="submit" disabled={saving || !count}>
          {saving ? $t('saving_book') : `${$t('ai_save')} (${count})`}
        </button>
      </div>
    </form>
  {/if}
</Modal>

<style>
  /* Native controls, such as the date picker, follow the theme. */
  :global(:root[data-theme='dark']) form {
    color-scheme: dark;
  }
  .ask {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--space-2) var(--space-3);
  }
  .ask label {
    display: flex;
    flex: 1 1 14rem;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .note {
    flex-basis: 100%;
  }
  .note,
  .status,
  .current {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .status:not(:empty) {
    margin-top: var(--space-4);
  }
  .error {
    margin: var(--space-3) 0 0;
    color: var(--danger);
  }
  ul {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    margin: var(--space-3) 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
  }
  li.accepted {
    border-color: var(--accent);
    background: var(--accent-weak);
  }
  .accept {
    display: flex;
    align-items: center;
    gap: var(--space-2);
    cursor: pointer;
  }
  .current {
    max-height: 8rem;
    overflow-y: auto;
    overflow-wrap: anywhere;
    white-space: pre-line;
  }
  .proposed :global(input),
  textarea,
  select {
    width: 100%;
    min-width: 0;
    box-sizing: border-box;
    font-size: var(--text-base);
  }
  textarea {
    resize: vertical;
    font-family: inherit;
  }
  .series {
    display: grid;
    grid-template-columns: 1fr 6rem;
    gap: var(--space-2);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
