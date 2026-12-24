<script lang="ts">
  import googleLogo from '../assets/powered-by-google.png';
  import { api, authBlob, type Answer, type Proposals } from '../lib/api';
  import { explain, languageName, locale, t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import ListInput from './ListInput.svelte';
  import Modal from './Modal.svelte';

  type Source = { id: string; name: string; server: string };
  type Field = 'cover' | 'comments' | 'series' | 'publisher' | 'pubdate' | 'languages' | 'isbn';
  type State = { asking: boolean; answer?: Answer; error?: string };
  /** A value, and all the sources that gave it. */
  type Candidate = { key: string; text: string; origins: Source[] };
  type Image = { blob: Blob; url: string; size: string };

  let { book, onClose, onSaved }: { book: any; onClose: () => void; onSaved: () => void } =
    $props();

  // The dialog works on the book as it was when it opened.
  // svelte-ignore state_referenced_locally
  const original = book;
  const sources: Source[] = original.sources;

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
  let asked = $state(sources.map((s) => s.id));
  let states = $state<Record<string, State>>({});
  let images = $state.raw<Record<string, Image>>({});
  /** The candidate taken for each field. It can then be corrected in the form. */
  let taken = $state<Partial<Record<Field, string>>>({});
  let form = $state(empty());
  let saving = $state(false);
  let error = $state('');
  let tagInput = $state<ListInput>();
  // Answers to a former question are of no use.
  let round = 0;

  const asking = $derived(Object.values(states).some((s) => s.asking));
  const found = $derived(merge());
  const count = $derived(Object.values(taken).filter(Boolean).length + (form.tags.length ? 1 : 0));
  const nothing = $derived(
    !asking &&
      Object.values(states).some((s) => s.answer) &&
      !Object.values(found).some((list) => list.length),
  );

  function empty() {
    return {
      comments: '',
      tags: [] as string[],
      series: '',
      series_index: 1 as number | null,
      publisher: '',
      pubdate: '',
      languages: '',
      isbn: '',
    };
  }

  /** Puts the answers together: the same value from two sources is shown once. */
  function merge(): Record<Field | 'tags', Candidate[]> {
    const out: Record<Field | 'tags', Candidate[]> = {
      cover: [],
      comments: [],
      tags: [],
      series: [],
      publisher: [],
      pubdate: [],
      languages: [],
      isbn: [],
    };
    for (const source of sources) {
      const answer = states[source.id]?.answer;
      if (!answer) continue;
      const add = (field: Field | 'tags', text: string | undefined, key = text?.toLowerCase()) => {
        if (!text || !key) return;
        const same = out[field].find((c) => c.key === key);
        if (same) same.origins.push(source);
        else out[field].push({ key, text, origins: [source] });
      };
      const p: Proposals = answer.proposals;
      if (images[source.id]) add('cover', source.name, source.id);
      add('comments', p.comments);
      p.tags?.forEach((tag) => add('tags', tag));
      add('series', p.series && `${p.series}${p.series_index != null ? ` #${p.series_index}` : ''}`);
      add('publisher', p.publisher);
      add('pubdate', p.pubdate);
      add('languages', p.languages?.[0]);
      add('isbn', p.isbn);
    }
    return out;
  }

  function forgetImages(): void {
    Object.values(images).forEach((image) => URL.revokeObjectURL(image.url));
    images = {};
  }
  $effect(() => () => {
    round = -1;
    forgetImages();
  });

  function ask(e: Event): void {
    e.preventDefault();
    if (asking || !asked.length) return;
    round += 1;
    error = '';
    taken = {};
    form = empty();
    forgetImages();
    states = Object.fromEntries(asked.map((id) => [id, { asking: true }]));
    localStorage.setItem(KEY, language);
    const code = language === 'book' ? bookLanguage! : language;
    for (const id of asked) void askOne(id, code, round);
  }

  async function askOne(id: string, code: string, mine: number): Promise<void> {
    try {
      const answer = await api.proposals(original.id, id, code);
      if (mine !== round) return;
      states[id] = { asking: false, answer };
      if (answer.cover) await loadCover(id, answer.cover, mine);
    } catch (err) {
      if (mine === round) states[id] = { asking: false, error: $explain(err) };
    }
  }

  async function loadCover(id: string, path: string, mine: number): Promise<void> {
    // The rest of the answer is good without it.
    const blob = await authBlob(`/books/${original.id}/proposals/covers/${path}`).catch(() => null);
    const bitmap = blob && (await createImageBitmap(blob).catch(() => null));
    if (!blob || !bitmap || mine !== round) return;
    const size = `${bitmap.width} × ${bitmap.height}`;
    images = { ...images, [id]: { blob, url: URL.createObjectURL(blob), size } };
  }

  function take(field: Field, candidate: Candidate | null): void {
    taken[field] = candidate?.key;
    if (!candidate || field === 'cover') return;
    const p = states[candidate.origins[0].id].answer!.proposals;
    if (field === 'series') {
      form.series = p.series ?? '';
      form.series_index = p.series_index ?? 1;
    } else {
      form[field] = candidate.text;
    }
  }

  function hasTag(tag: string): boolean {
    return form.tags.some((t) => t.toLowerCase() === tag.toLowerCase());
  }
  function toggleTag(tag: string): void {
    form.tags = hasTag(tag)
      ? form.tags.filter((t) => t.toLowerCase() !== tag.toLowerCase())
      : [...form.tags, tag];
  }

  /** What was accepted, in the way that an edit of the book takes it. */
  function changes(): Record<string, unknown> {
    const now = $state.snapshot(form);
    const out: Record<string, unknown> = {};
    if (now.tags.length) out.tags = [...new Set([...original.tags, ...now.tags])];
    if (taken.comments) out.comments = now.comments;
    if (taken.series) {
      out.series = now.series;
      out.series_index = now.series_index ?? 1;
    }
    if (taken.publisher) out.publisher = now.publisher;
    if (taken.pubdate) out.pubdate = now.pubdate;
    if (taken.languages) out.languages = now.languages.trim() ? [now.languages.trim()] : [];
    if (taken.isbn) {
      const others = original.identifiers.filter((i: any) => i.type.toLowerCase() !== 'isbn');
      const isbn = now.isbn.trim();
      out.identifiers = isbn ? [...others, { type: 'isbn', val: isbn }] : others;
    }
    return out;
  }

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    tagInput?.commit();
    if (saving || !count) return;
    saving = true;
    error = '';
    try {
      const edit = changes();
      if (Object.keys(edit).length) await api.editBook(original.id, edit);
      if (taken.cover) await api.replaceCover(original.id, images[taken.cover].blob);
      onSaved();
    } catch (err) {
      error = $explain(err);
    }
    saving = false;
  }

  function suggestTags(text: string): Promise<string[]> {
    return api.suggestions([original.library_id], 'tags', text).then((r) => r.values);
  }

  const labels: Record<Field, string> = $derived({
    cover: $t('src_cover'),
    comments: $t('comments'),
    series: $t('series'),
    publisher: $t('publisher'),
    pubdate: $t('published'),
    languages: $t('languages'),
    isbn: 'ISBN',
  });
  const current: Record<Field, string> = $derived({
    cover: '',
    comments: original.comments ?? '',
    series: original.series ? `${original.series} #${original.series_index}` : '',
    publisher: original.publisher ?? '',
    pubdate: (original.pubdate ?? '').slice(0, 10),
    languages: original.languages.map((c: string) => languageName(c, $locale)).join(', '),
    isbn: original.isbn ?? '',
  });
</script>

{#snippet from(origins: Source[])}
  <span class="origins">
    {#each origins as source (source.id)}
      {const page = $derived(states[source.id]?.answer?.matched?.url)}
      {#if source.id === 'ai'}
        <span class={{ alone: origins.length === 1 }}>
          {source.name}{origins.length === 1 ? ` – ${$t('src_ai_alone')}` : ''}
        </span>
      {:else if page}
        <a href={page} target="_blank" rel="noreferrer">{source.name} ↗</a>
      {:else}
        <span>{source.name}</span>
      {/if}
    {/each}
  </span>
{/snippet}

{#snippet field(name: Field, input?: import('svelte').Snippet)}
  {#if found[name].length}
    <fieldset class={{ taken: taken[name] }}>
      <legend>{labels[name]}</legend>
      <label class="candidate">
        <input
          type="radio"
          name={`proposal-${name}`}
          checked={!taken[name]}
          onchange={() => take(name, null)}
        />
        {#if name === 'cover'}
          <span class="value">
            {$t('src_keep')}
            <span class="thumb">
              <Cover bookId={original.id} hasCover={original.has_cover} alt={$t('src_current')} />
            </span>
          </span>
        {:else}
          <span class="value">{$t('src_keep')} {current[name] || $t('src_empty')}</span>
        {/if}
      </label>
      {#each found[name] as candidate (candidate.key)}
        <div class="candidate">
          <input
            id={`${name}-${candidate.key}`}
            type="radio"
            name={`proposal-${name}`}
            checked={taken[name] === candidate.key}
            onchange={() => take(name, candidate)}
          />
          <div class="value">
            <label for={`${name}-${candidate.key}`}>
              {#if name === 'cover'}
                <img src={images[candidate.key].url} alt={$t('src_cover')} />
                {images[candidate.key].size}
              {:else if name === 'languages'}{languageName(candidate.text, $locale)}
              {:else}{candidate.text}{/if}
            </label>
            {@render from(candidate.origins)}
          </div>
        </div>
      {/each}
      {#if taken[name] && input}
        <div class="correct">
          <span>{$t('src_correct')}</span>
          {@render input()}
        </div>
      {/if}
    </fieldset>
  {/if}
{/snippet}

<Modal title={$t('src_complete')} {onClose} wide>
  <form class="ask" onsubmit={ask}>
    <div class="sources" role="group" aria-label={$t('src_sources')}>
      {#each sources as source (source.id)}
        <label>
          <input type="checkbox" bind:group={asked} value={source.id} disabled={asking} />
          <span>
            {source.id === 'ai' ? `${$t('src_ai')} ${source.name}` : source.name}
            <small>({source.server})</small>
          </span>
        </label>
      {/each}
    </div>
    {#if asked.includes('ai')}
      <label class="language">
        {$t('src_language')}
        <select bind:value={language} disabled={asking}>
          {#if bookLanguage}
            <option value="book">
              {$t('src_book_language')} ({languageName(bookLanguage, $locale)})
            </option>
          {/if}
          {#each languages as { code, name } (code)}<option value={code}>{name}</option>{/each}
        </select>
      </label>
    {/if}
    <button type="submit" disabled={asking || saving || !asked.length}>{$t('src_ask')}</button>
    <p class="note">
      {$t('src_sent')}
      {#if asked.includes('ai')}{$t('src_sent_ai')}{/if}
      {$t('src_not_saved')}
    </p>
  </form>

  <ul class="status" role="status">
    {#each sources as source (source.id)}
      {const s = $derived(states[source.id])}
      {#if s}
        <li class={{ failed: s.error }}>
          <strong>{source.name}</strong>
          {#if s.asking}{$t(source.id === 'ai' ? 'src_asking_ai' : 'src_asking')}
          {:else if s.error}{s.error}
          {:else if s.answer?.matched}
            {const m = $derived(s.answer.matched)}
            {$t(m.by_isbn ? 'src_by_isbn' : 'src_by_title')}
            {#if m.url}<a href={m.url} target="_blank" rel="noreferrer">{m.title} ↗</a>
            {:else}<em>{m.title}</em>{/if}{m.authors.length ? `, ${m.authors.slice(0, 3).join(', ')}` : ''}.
            {#if !m.by_isbn}{$t('src_other_edition')}{/if}
          {:else if source.id === 'ai'}{$t('src_ai_answered')}
          {:else}{$t('src_not_found')}{/if}
          {#if source.id === 'google_books' && s.answer?.matched}
            <img src={googleLogo} alt="Powered by Google" width="62" height="30" />
          {/if}
        </li>
      {/if}
    {/each}
    {#if nothing}<li>{$t('src_nothing')}</li>{/if}
  </ul>

  {#if Object.values(found).some((list) => list.length)}
    <form class="review" onsubmit={save}>
      {@render field('cover')}

      {#snippet comments()}
        <textarea rows="6" bind:value={form.comments} aria-label={labels.comments}></textarea>
      {/snippet}
      {@render field('comments', comments)}

      {#if found.tags.length}
        <fieldset class={{ taken: form.tags.length }}>
          <legend>{$t('src_new_tags')}</legend>
          <p class="note">{$t('src_current')} {original.tags.join(', ') || $t('src_empty')}</p>
          {#each found.tags as candidate (candidate.key)}
            <div class="candidate">
              <input
                id={`tags-${candidate.key}`}
                type="checkbox"
                checked={hasTag(candidate.text)}
                onchange={() => toggleTag(candidate.text)}
              />
              <div class="value tag">
                <label for={`tags-${candidate.key}`}>{candidate.text}</label>
                {@render from(candidate.origins)}
              </div>
            </div>
          {/each}
          {#if form.tags.length}
            <div class="correct">
              <ListInput
                bind:this={tagInput}
                label={$t('src_correct')}
                bind:values={form.tags}
                suggest={suggestTags}
              />
            </div>
          {/if}
        </fieldset>
      {/if}

      {#snippet series()}
        <div class="series">
          <input bind:value={form.series} aria-label={labels.series} />
          <input
            type="number"
            step="any"
            bind:value={form.series_index}
            aria-label={$t('series_index')}
          />
        </div>
      {/snippet}
      {@render field('series', series)}

      {#snippet publisher()}
        <input bind:value={form.publisher} aria-label={labels.publisher} />
      {/snippet}
      {@render field('publisher', publisher)}

      {#snippet pubdate()}
        <input type="date" bind:value={form.pubdate} aria-label={labels.pubdate} />
      {/snippet}
      {@render field('pubdate', pubdate)}

      {#snippet lang()}
        <input bind:value={form.languages} aria-label={labels.languages} />
      {/snippet}
      {@render field('languages', lang)}

      {#snippet isbn()}
        <input bind:value={form.isbn} aria-label={labels.isbn} />
      {/snippet}
      {@render field('isbn', isbn)}

      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="actions">
        <button type="button" class="ghost" onclick={onClose}>{$t('cancel')}</button>
        <button type="submit" disabled={saving || !count}>
          {saving ? $t('saving_book') : `${$t('src_save')} (${count})`}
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
    gap: var(--space-3);
  }
  .sources {
    display: flex;
    flex-basis: 100%;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-4);
  }
  .sources label {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
    overflow-wrap: anywhere;
  }
  small {
    color: var(--muted);
  }
  .language {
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
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .status {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    margin: var(--space-4) 0 0;
    padding: 0;
    list-style: none;
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  .status:empty {
    display: none;
  }
  .status img {
    vertical-align: middle;
  }
  .failed,
  .error {
    margin: 0;
    color: var(--danger);
  }
  .review {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    margin-top: var(--space-4);
  }
  fieldset {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    min-width: 0;
    margin: 0;
    padding: var(--space-2) var(--space-3) var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-sm);
  }
  fieldset.taken {
    border-color: var(--accent);
  }
  legend {
    padding: 0 var(--space-1);
    font-weight: 600;
  }
  .candidate {
    display: flex;
    align-items: baseline;
    gap: var(--space-2);
  }
  .candidate > input {
    flex: none;
  }
  .value {
    flex: 1;
    min-width: 0;
    max-height: 14rem;
    overflow-y: auto;
    overflow-wrap: anywhere;
    white-space: pre-line;
  }
  .value.tag {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-3);
  }
  .value label {
    display: block;
    cursor: pointer;
  }
  .value img {
    display: block;
    max-height: 11rem;
    max-width: 100%;
    border-radius: var(--radius-sm);
  }
  .thumb {
    display: block;
    width: 5rem;
  }
  .origins {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-3);
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .alone {
    font-style: italic;
  }
  .correct {
    padding-left: var(--space-5, 1.5rem);
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .correct :global(input),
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
