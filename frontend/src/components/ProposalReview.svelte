<script lang="ts" module>
  import type { Answer, Source } from '../lib/api';

  export type AskedSource = Pick<Source, 'id' | 'name'>;
  /** How far a source is with its answer. */
  export type State = { asking: boolean; answer?: Answer; error?: string };
</script>

<script lang="ts">
  import type { Snippet } from 'svelte';
  import googleLogo from '../assets/powered-by-google.png';
  import { api, authBlob, type BookRecord, type Proposals } from '../lib/api';
  import { licenses, takenFrom } from '../lib/completion';
  import { nameModules } from '../lib/modules';
  import { keepNewIdentifiers } from '../lib/identifiers';
  import { dateChange } from '../lib/issues';
  import { explain, issueDate, t, tFor } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { languageName } from '../lib/languages';
  import { roles, type Roles } from '../lib/people';
  import { holdDialog } from '../lib/unsaved.svelte';
  import Cover from './Cover.svelte';
  import IssueDate from './IssueDate.svelte';
  import LanguagesInput from './LanguagesInput.svelte';
  import ListInput from './ListInput.svelte';

  type Field =
    | 'cover'
    | 'authors'
    | 'roles'
    | 'comments'
    | 'series'
    | 'publisher'
    | 'pubdate'
    | 'languages'
    | 'isbn';
  /** A value, and all the sources that gave it. */
  type Candidate = { key: string; text: string; origins: AskedSource[] };
  type Image = { blob: Blob; url: string; size: string };

  // Shows what sources say of a book next to what it has, and saves what is
  // chosen. Use a {#key} to start again.
  let {
    book,
    sources,
    states,
    saveLabel,
    actions,
    saving = $bindable(false),
    blocked = false,
    changed = $bindable(false),
    onSaved,
    onEdited,
  }: {
    book: BookRecord;
    sources: AskedSource[];
    states: Record<string, State>;
    saveLabel?: string;
    /** Other buttons, next to the one that saves. */
    actions?: Snippet;
    /** What was chosen is being saved. */
    saving?: boolean;
    /** What is around is not ready for another answer. */
    blocked?: boolean;
    /** Something was chosen, which starting again would lose. */
    changed?: boolean;
    onSaved: () => void;
    /** The texts are saved, but the cover was refused. */
    onEdited?: () => void;
  } = $props();

  $effect(() => nameModules(sources.map(({ id }) => id)));

  // Values are compared with the book as it was at first.
  // svelte-ignore state_referenced_locally
  const original = book;
  const FIELDS: Field[] = [
    'cover',
    'authors',
    'roles',
    'comments',
    'series',
    'publisher',
    'pubdate',
    'languages',
    'isbn',
  ];

  let images = $state.raw<Record<string, Image>>({});
  /** The candidate taken for each field. It can then be corrected in the form. */
  let taken = $state<Partial<Record<Field, string>>>({});
  let form = $state({
    authors: [] as string[],
    roles: {} as Roles,
    comments: '',
    tags: [] as string[],
    series: '',
    series_index: 1 as number | null,
    publisher: '',
    pubdate: '',
    languages: [] as string[],
    isbn: '',
  });
  let error = $state('');
  const here = presence();
  let tagInput = $state<ListInput>();
  let authorInput = $state<ListInput>();
  let languageInput = $state<LanguagesInput>();

  const asking = $derived(Object.values(states).some((s) => s.asking));
  const found = $derived(merge());
  const count = $derived(Object.values(taken).filter(Boolean).length + (form.tags.length ? 1 : 0));
  const nothing = $derived(
    !asking &&
      Object.values(states).some((s) => s.answer) &&
      !Object.values(found).some((list) => list.length),
  );

  holdDialog(() => count > 0 && 'changes');
  $effect(() => {
    changed = count > 0;
  });

  /** What makes two spellings the same. Marks other than accents change the letters of many scripts. */
  function plain(text: string): string {
    const bare = text.normalize('NFD').replace(/[\u0300-\u036f]/g, '');
    const letters = bare.replace(/[^\p{L}\p{N}\p{M}+#]/gu, '');
    return letters.toLowerCase() || text;
  }

  /** Who did what, on one line. */
  function credits(people: Roles): string {
    const known = roles.filter((role) => people[role]?.length);
    return known.map((role) => `${people[role]!.join(', ')} (${$t(`role_${role}`)})`).join(' – ');
  }

  /** Puts the answers together: the same value from two sources is shown once. */
  function merge(): Record<Field | 'tags', Candidate[]> {
    const out: Record<Field | 'tags', Candidate[]> = {
      cover: [],
      authors: [],
      roles: [],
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
      if (!answer || answer.error) continue;
      const add = (field: Field | 'tags', text: string | undefined, key = text && plain(text)) => {
        if (!text || !key) return;
        const same = out[field].find((c) => c.key === key);
        if (!same) out[field].push({ key, text, origins: [source] });
        else if (!same.origins.includes(source)) same.origins.push(source);
      };
      const p: Proposals = answer.proposals;
      if (images[source.id]) add('cover', source.name, source.id);
      add('authors', p.authors?.join(', '));
      add('roles', p.roles && credits(p.roles));
      add('comments', p.comments);
      p.tags?.forEach((tag) => add('tags', tag));
      add(
        'series',
        p.series && `${p.series}${p.series_index != null ? ` #${p.series_index}` : ''}`,
        // The volume 1.5 is not the volume 15.
        p.series && `${plain(p.series)} ${p.series_index ?? ''}`,
      );
      add('publisher', p.publisher);
      add('pubdate', p.pubdate);
      add('languages', p.languages?.map($languageName).join(', '));
      add('isbn', p.isbn);
    }
    return out;
  }

  // Covers come after the rest, which is good without them.
  // eslint-disable-next-line svelte/prefer-svelte-reactivity -- the effect that changes it must not run again for it
  const asked = new Set<string>();
  let gone = false;
  $effect(() => {
    for (const { id } of sources) {
      const cover = states[id]?.answer?.cover;
      if (!cover || asked.has(id)) continue;
      asked.add(id);
      void loadCover(id, cover);
    }
  });
  $effect(() => () => {
    gone = true;
    Object.values(images).forEach((image) => URL.revokeObjectURL(image.url));
  });

  async function loadCover(id: string, path: string): Promise<void> {
    const blob = await authBlob(`/books/${original.id}/proposals/covers/${path}`).catch(() => null);
    const bitmap = blob && (await createImageBitmap(blob).catch(() => null));
    if (!blob || !bitmap || gone) return;
    const size = `${bitmap.width} × ${bitmap.height}`;
    images = { ...images, [id]: { blob, url: URL.createObjectURL(blob), size } };
  }

  function take(field: Field, candidate: Candidate | null): void {
    taken[field] = candidate?.key;
    if (!candidate || field === 'cover') return;
    const p = states[candidate.origins[0].id].answer!.proposals;
    if (field === 'series') {
      form.series = p.series ?? '';
      form.series_index = p.series_index ?? original.series_index ?? 1;
    } else if (field === 'authors') {
      form.authors = p.authors ?? [];
    } else if (field === 'roles') {
      form.roles = p.roles ?? {};
    } else if (field === 'languages') {
      form.languages = p.languages ?? [];
    } else {
      form[field] = candidate.text;
    }
  }

  /** Takes the first value of each field that the book does not have, and all tags. */
  function takeMissing(): void {
    for (const field of FIELDS) {
      const missing = field === 'cover' ? !original.has_cover : !current[field];
      if (missing && !taken[field] && found[field].length) take(field, found[field][0]);
    }
    for (const { text } of found.tags) if (!hasTag(text)) toggleTag(text);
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
    if (taken.authors) out.authors = now.authors;
    if (taken.roles) out.roles = now.roles;
    if (taken.comments) out.comments = now.comments;
    if (taken.series) {
      out.series = now.series;
      out.series_index = now.series_index ?? 1;
    }
    if (taken.publisher) out.publisher = now.publisher;
    if (taken.pubdate) Object.assign(out, dateChange(now.pubdate));
    if (taken.languages) out.languages = now.languages;
    if (taken.isbn) {
      const others = original.identifiers.filter((i) => i.type.toLowerCase() !== 'isbn');
      const isbn = now.isbn.trim();
      out.identifiers = isbn ? [...others, { type: 'isbn', val: isbn }] : others;
    }
    // Even if they were corrected: they come from there.
    const fields = FIELDS.filter((name) => name !== 'cover' && taken[name]);
    const from = takenFrom(
      [
        ...fields.map((name) => ({
          field: name,
          origins: found[name].find(({ key }) => key === taken[name])?.origins ?? [],
        })),
        ...found.tags
          .filter(({ text }) => hasTag(text))
          .map(({ origins }) => ({ field: 'tags' as const, origins })),
      ].map(({ field, origins }) => ({ field, sources: origins.map(({ id }) => id) })),
    );
    if (from.length) {
      out.taken = from.map((what) => ({
        ...what,
        url: states[what.source]?.answer?.matched?.url ?? undefined,
      }));
    }
    return out;
  }

  /** What follows can fail, and be tried again. */
  let savedCover: string | undefined;

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    tagInput?.commit();
    authorInput?.commit();
    if (saving || blocked || !count || languageInput?.commit() === false) return;
    saving = true;
    error = '';
    let isEdited = false;
    try {
      const edit = changes();
      await keepNewIdentifiers(original, edit);
      if (Object.keys(edit).length) {
        await api.editBook(original.id, edit);
        isEdited = true;
      }
      if (taken.cover && taken.cover !== savedCover) {
        await api.replaceCover(original.id, images[taken.cover].blob);
        savedCover = taken.cover;
      }
      onSaved();
    } catch (err) {
      error = $explain(err);
      if (here.gone) tellLate(original.title, error);
      if (isEdited) onEdited?.();
    }
    saving = false;
  }

  const suggest = (field: string) => (text: string) =>
    api.suggestions([original.library_id], field, text).then((r) => r.values);

  const labels: Record<Field, string> = $derived({
    cover: $t('src_cover'),
    authors: $t('authors'),
    roles: $t('src_roles'),
    comments: $t('comments'),
    series: $tFor('series', original.type),
    publisher: $t('publisher'),
    pubdate: $t('published'),
    languages: $t('languages'),
    isbn: 'ISBN',
  });
  const current: Record<Field, string> = $derived({
    cover: '',
    authors: original.authors.join(', '),
    roles: '',
    comments: original.comments ?? '',
    series: original.series ? `${original.series} #${original.series_index}` : '',
    publisher: original.publisher ?? '',
    pubdate: original.pubdate ? $issueDate(original.pubdate) : '',
    languages: original.languages.map($languageName).join(', '),
    isbn: original.isbn ?? '',
  });
</script>

{#snippet from(origins: AskedSource[])}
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
      {const license = $derived($licenses[source.id])}
      {#if license?.url}
        <a href={license.url} target="_blank" rel="noreferrer">{license.name}</a>
      {:else if license}
        <span>{license.name}</span>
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
              <Cover
                bookId={original.id}
                hasCover={original.has_cover}
                alt={$t('src_current')}
                title={original.title}
              />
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
              {:else}{name === 'pubdate' ? $issueDate(candidate.text) : candidate.text}{/if}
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
          {#if m.url}<a href={m.url} target="_blank" rel="noreferrer">{m.title || source.name} ↗</a>
          {:else}<em>{m.title}</em>{/if}{m.authors.length
            ? `, ${m.authors.slice(0, 3).join(', ')}`
            : ''}.
          {#if !m.by_isbn}{$t('src_other_edition')}{/if}
        {:else if source.id === 'ai'}{$t('src_ai_answered')}
        {:else}{$t('src_not_found')}{/if}
        {#if source.id === 'google_books' && s.answer?.matched}
          <img src={googleLogo} alt="Powered by Google" width="62" height="30" />
        {/if}
      </li>
    {/if}
  {/each}
  {#if nothing}
    <li>
      {$t('src_nothing')}
      {#if book.offers?.length}
        {$t('find_on')}
        {#each book.offers as { name, url }, i (i)}
          {i ? ' · ' : ''}<a href={url} target="_blank" rel="noopener noreferrer">{name} ↗</a>
        {/each}
      {/if}
    </li>
  {/if}
</ul>

{#if Object.values(found).some((list) => list.length)}
  <form class="review" onsubmit={save}>
    <button type="button" class="missing" onclick={takeMissing}>{$t('src_take_missing')}</button>
    {@render field('cover')}

    {#snippet authors()}
      <ListInput
        bind:this={authorInput}
        label={$t('authors')}
        bind:values={form.authors}
        suggest={suggest('authors')}
      />
    {/snippet}
    {@render field('authors', authors)}
    {@render field('roles')}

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
              suggest={suggest('tags')}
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
          aria-label={$tFor('series_index', original.type)}
        />
      </div>
    {/snippet}
    {@render field('series', series)}

    {#snippet publisher()}
      <input bind:value={form.publisher} aria-label={labels.publisher} />
    {/snippet}
    {@render field('publisher', publisher)}

    {#snippet pubdate()}
      {#key taken.pubdate}
        <IssueDate ofBook bind:value={form.pubdate} label={labels.pubdate} />
      {/key}
    {/snippet}
    {@render field('pubdate', pubdate)}

    {#snippet lang()}
      <LanguagesInput
        bind:this={languageInput}
        library={original.library_id}
        label={labels.languages}
        bind:values={form.languages}
      />
    {/snippet}
    {@render field('languages', lang)}

    {#snippet isbn()}
      <input bind:value={form.isbn} aria-label={labels.isbn} />
    {/snippet}
    {@render field('isbn', isbn)}

    {#if error}<p class="error" role="alert">{error}</p>{/if}
    <div class="actions">
      {@render actions?.()}
      <button type="submit" disabled={saving || blocked || !count}>
        {saving ? $t('saving_book') : `${saveLabel ?? $t('src_save')} (${count})`}
      </button>
    </div>
  </form>
{/if}

<style>
  /* Native controls, such as the date picker, follow the theme. */
  :global(:root[data-theme='dark']) form {
    color-scheme: dark;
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
    font-weight: var(--weight-medium);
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
    padding-left: var(--space-5);
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .correct :global(input),
  textarea {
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
  .missing {
    align-self: start;
  }
</style>
