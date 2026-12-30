<script lang="ts">
  import { api, type BookRecord, type Publication } from '../lib/api';
  import { types, type DocumentType } from '../lib/browse.svelte';
  import { keepNewIdentifiers, repeatedType } from '../lib/identifiers';
  import { explain, fill, shownTitle, t, tFor } from '../lib/i18n';
  import { frequencies, isPeriodical, type Frequency } from '../lib/issues';
  import {
    roles,
    setRole,
    setWithoutRole,
    withoutRole,
    type People,
    type Roles,
  } from '../lib/people';
  import { notices } from '../lib/notices.svelte';
  import { draft } from '../lib/unsaved.svelte';
  import IssueDate from './IssueDate.svelte';
  import LanguagesInput from './LanguagesInput.svelte';
  import ListInput from './ListInput.svelte';
  import Modal from './Modal.svelte';

  let {
    book,
    onClose,
    onSaved,
    onEdited,
  }: {
    book: BookRecord;
    onClose: () => void;
    onSaved: (id: string) => void;
    /** The book has changed, without the end that this dialog waits for. */
    onEdited: (id: string) => void;
  } = $props();

  // The dialog edits a copy taken when it opens.
  // svelte-ignore state_referenced_locally
  const original = book;

  // Composite columns are computed by Calibre and cannot be edited.
  const columns = original.custom_columns.filter((c) => c.datatype !== 'composite');

  function initial() {
    const custom: Record<string, string[]> = {};
    for (const c of columns) {
      custom[c.label] = original.custom
        .filter((v) => v.label === c.label)
        .map((v) => (c.datatype === 'datetime' ? v.value.slice(0, 10) : v.value));
    }
    return {
      type: original.type,
      // That of an issue may be made from the rest.
      title: isPeriodical(original.type) && original.issue.title_built ? '' : original.title,
      authors: [...original.authors],
      roles: Object.fromEntries(
        roles.map((role) => [role, [...(original.roles[role] ?? [])]]),
      ) as Roles,
      series: original.series ?? '',
      series_index: original.series_index as number | null,
      issue: {
        number: original.issue.number ?? '',
        date: original.issue.date ?? '',
        edition: original.issue.edition ?? '',
        frequency: original.issue.frequency ?? ('' as Frequency | ''),
        issn: original.issue.issn ?? '',
      },
      publisher: original.publisher ?? '',
      pubdate: (original.pubdate ?? '').slice(0, 10),
      languages: [...original.languages],
      tags: [...original.tags],
      identifiers: original.identifiers.map((i) => ({ ...i })),
      comments: original.comments ?? '',
      custom,
    };
  }

  const before = initial();
  let form = $state(initial());
  let cover = $state<Blob | null>(null);
  const edited = draft(() => [form, !!cover]);
  let coverUrl = $state('');
  let busy = $state(false);
  let error = $state('');
  let options = $state<Record<string, string[]>>({});
  let lists: ListInput[] = $state([]);
  let languages = $state<LanguagesInput>();
  let roleLists: ListInput[] = $state([]);

  let gone = false;
  $effect(() => () => {
    gone = true;
    URL.revokeObjectURL(coverUrl);
  });

  const periodical = $derived(isPeriodical(form.type));
  let publications = $state.raw<Publication[]>([]);
  $effect(() => {
    if (!periodical) return;
    api.publications([original.library_id]).then(
      (r) => {
        publications = r.publications;
        showKnown();
      },
      () => {}, // Names can still be typed.
    );
  });
  /** That of the issues that are already there. */
  function knownFrequency(name: string): Frequency | '' {
    const known = publications.find((p) => p.name === name.trim());
    return (known ? known.frequency : name === before.series && before.issue.frequency) || '';
  }
  function knownIssn(name: string): string {
    const known = publications.find((p) => p.name === name.trim());
    return (known ? known.issn : name === before.series && before.issue.issn) || '';
  }
  /** What the person wrote themselves, and not what is known of the publication. */
  let written = $state({ frequency: false, issn: false });
  function showKnown(): void {
    if (!written.frequency) form.issue.frequency = knownFrequency(form.series);
    if (!written.issn) form.issue.issn = knownIssn(form.series);
  }
  function setPublication(name: string): void {
    form.series = name;
    // It has its own already.
    if (publications.some((p) => p.name === name.trim())) {
      written = { frequency: false, issn: false };
    }
    showKnown();
  }
  /** The title that the issue has without one of its own. */
  const builtTitle = $derived(
    form.series.trim()
      ? $shownTitle({
          type: form.type,
          title: '',
          issue: {
            publication: form.series.trim(),
            frequency: form.issue.frequency || null,
            number: form.issue.number.trim(),
            date: form.issue.date,
            edition: form.issue.edition.trim(),
            issn: null,
            title_built: true,
          },
        })
      : '',
  );

  /** A book that becomes an issue already has some of what describes it. */
  function setType(type: DocumentType): void {
    const [was, is] = [periodical, isPeriodical(type)];
    if (is && !was) {
      if (form.pubdate !== before.pubdate) form.issue.date = form.pubdate;
      if (original.issue.title_built && form.title === original.title) form.title = '';
      if (form.series.trim()) {
        if (!form.issue.number && !original.issue.title_built) {
          form.issue.number = `${form.series_index ?? ''}`;
        }
      } else {
        form.series = form.title;
        form.title = '';
      }
    } else if (was && !is && !form.title.trim()) {
      form.title = builtTitle;
    }
    form.type = type;
  }

  function suggest(field: string) {
    return (text: string): Promise<string[]> =>
      api.suggestions([original.library_id], field, text).then((r) => r.values);
  }

  let timer: ReturnType<typeof setTimeout> | undefined;
  function suggestInto(field: string, text: string): void {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      if (text.trim()) options[field] = await suggest(field)(text.trim()).catch(() => []);
    }, 200);
  }

  /** The cover that was picked is not ready yet. */
  let drawing = $state(false);

  let picks = 0;
  /** Converts any image the browser can read to a JPEG of a reasonable size. */
  async function pickCover(e: Event): Promise<void> {
    const file = (e.currentTarget as HTMLInputElement).files?.[0];
    if (!file) return;
    error = '';
    const mine = ++picks;
    drawing = true;
    try {
      const image = await createImageBitmap(file);
      const scale = Math.min(1, 1600 / Math.max(image.width, image.height));
      const canvas = document.createElement('canvas');
      canvas.width = Math.max(1, Math.round(image.width * scale));
      canvas.height = Math.max(1, Math.round(image.height * scale));
      const context = canvas.getContext('2d')!;
      // JPEG has no transparency, which would otherwise turn black.
      context.fillStyle = '#fff';
      context.fillRect(0, 0, canvas.width, canvas.height);
      context.drawImage(image, 0, 0, canvas.width, canvas.height);
      const blob = await new Promise<Blob | null>((done) => canvas.toBlob(done, 'image/jpeg', 0.9));
      if (mine !== picks || gone) return;
      if (!blob) throw new Error('unreadable image');
      URL.revokeObjectURL(coverUrl);
      cover = blob;
      coverUrl = URL.createObjectURL(blob);
    } catch {
      if (mine === picks) error = $t('cover_unreadable');
    } finally {
      if (mine === picks) drawing = false;
    }
  }

  /** Only the fields that changed, so that the others keep their exact value. */
  function changes(): Record<string, unknown> {
    const { custom: nowCustom, issue: nowIssue, ...now } = $state.snapshot(form);
    const { custom: oldCustom, issue: oldIssue, ...old } = before;
    const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(now) as (keyof typeof now)[]) {
      if (!same(now[key], old[key])) out[key] = now[key];
    }
    if (out.series_index === null) out.series_index = 1;
    if (periodical) {
      // What is not on screen is kept as it is.
      for (const key of ['authors', 'roles', 'series_index', 'pubdate']) delete out[key];
      const from = {
        ...oldIssue,
        frequency: knownFrequency(now.series),
        issn: knownIssn(now.series),
      };
      const issue = Object.entries(nowIssue).filter(
        ([key, value]) =>
          value !== from[key as keyof typeof from] &&
          written[key as keyof typeof written] !== false,
      );
      if (issue.length) out.issue = Object.fromEntries(issue);
      // Emptied while the document was a book.
      if (!now.title.trim() && !original.issue.title_built) out.title = '';
    }
    const custom = Object.entries(nowCustom).filter(([k, v]) => !same(v, oldCustom[k]));
    if (custom.length) out.custom = Object.fromEntries(custom);
    return out;
  }

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    if (busy || drawing) return;
    [...lists, ...roleLists].forEach((l) => l?.commit());
    if (!languages!.commit()) return;
    const twice = repeatedType(form.identifiers);
    if (twice) {
      error = $fill($t('identifier_twice'), { type: twice });
      return;
    }
    busy = true;
    error = '';
    let isEdited = false;
    try {
      const edit = changes();
      await keepNewIdentifiers(original, edit);
      if (Object.keys(edit).length) {
        await api.editBook(original.id, edit);
        isEdited = true;
      }
      if (cover) await api.replaceCover(original.id, cover);
      // Another dialog can be open since.
      if (gone) onEdited(original.id);
      else onSaved(original.id);
    } catch (err) {
      error = $explain(err);
      if (gone) notices.add({ text: `${original.title}${$t('colon')} ${error}`, error: true });
      // The texts are saved, but not the cover.
      if (isEdited) onEdited(original.id);
    }
    busy = false;
  }

  function setPeople(people: People): void {
    form.authors = people.authors;
    form.roles = people.roles;
  }

  function single(label: string): string {
    return form.custom[label][0] ?? '';
  }
  function setSingle(label: string, value: string): void {
    form.custom[label] = value === '' ? [] : [value];
  }
</script>

<Modal title={$t('edit_metadata')} {onClose} {busy} wide changed={edited.changed}>
  <form onsubmit={save}>
    <label>
      {$t('type')}
      <select bind:value={() => form.type, setType}>
        {#each types as type (type)}<option value={type}>{$t(`type_${type}`)}</option>{/each}
      </select>
    </label>
    {#if periodical}
      <label>
        {$tFor('series', form.type)}
        <input
          bind:value={() => form.series, setPublication}
          list="edit-publications"
          autocomplete="off"
          required
        />
      </label>
      <datalist id="edit-publications">
        {#each publications as { name } (name)}<option value={name}></option>{/each}
      </datalist>
      <label>
        {$t('frequency')}
        <select
          bind:value={form.issue.frequency}
          onchange={() => (written.frequency = true)}
          aria-describedby="edit-frequency"
        >
          <option value="">{$t('frequency_none')}</option>
          {#each frequencies as f (f)}<option value={f}>{$t(`frequency_${f}`)}</option>{/each}
        </select>
      </label>
      <p class="hint full" id="edit-frequency">{$t('frequency_hint')}</p>
      <label>
        {$t('issn_optional')}
        <input
          bind:value={form.issue.issn}
          oninput={() => (written.issn = true)}
          autocomplete="off"
          placeholder="1234-567X"
        />
      </label>
      <label>
        {$t('issue_number')}
        <input bind:value={form.issue.number} autocomplete="off" />
      </label>
      <IssueDate bind:value={form.issue.date} frequency={form.issue.frequency || null} />
      <label>
        {$t('issue_edition')}
        <input bind:value={form.issue.edition} autocomplete="off" />
      </label>
    {/if}
    <label class={periodical ? '' : 'full'}>
      {$t(periodical ? 'issue_title' : 'book_title')}
      <input
        bind:value={form.title}
        required={!periodical}
        placeholder={periodical ? builtTitle : undefined}
      />
    </label>

    {#if form.type === 'comic'}
      {#each roles as role, i (role)}
        <ListInput
          bind:this={roleLists[i]}
          label={$t(`role_${role}`)}
          bind:values={
            () => form.roles[role] ?? [], (names) => setPeople(setRole(form, role, names))
          }
          suggest={suggest('authors')}
        />
      {/each}
      <ListInput
        bind:this={roleLists[roles.length]}
        label={$t('role_none')}
        bind:values={() => withoutRole(form), (names) => setPeople(setWithoutRole(form, names))}
        suggest={suggest('authors')}
      />
    {:else if !periodical}
      <div class="full">
        <ListInput
          bind:this={lists[0]}
          label={$t('authors')}
          bind:values={form.authors}
          suggest={suggest('authors')}
        />
      </div>
    {/if}

    {#if !periodical}
      <label>
        {$tFor('series', form.type)}
        <input
          bind:value={form.series}
          list="edit-series"
          oninput={() => suggestInto('series', form.series)}
          autocomplete="off"
        />
      </label>
      <label>
        {$tFor('series_index', form.type)}
        <input type="number" step="any" bind:value={form.series_index} />
      </label>
    {/if}
    <label>
      {$t('publisher')}
      <input
        bind:value={form.publisher}
        list="edit-publishers"
        oninput={() => suggestInto('publishers', form.publisher)}
        autocomplete="off"
      />
    </label>
    {#if !periodical}
      <label>
        {$t('published')}
        <input type="date" bind:value={form.pubdate} />
      </label>
    {/if}
    <datalist id="edit-series">
      {#each options.series ?? [] as o (o)}<option value={o}></option>{/each}
    </datalist>
    <datalist id="edit-publishers">
      {#each options.publishers ?? [] as o (o)}<option value={o}></option>{/each}
    </datalist>

    <ListInput
      bind:this={lists[1]}
      label={$t('tags')}
      bind:values={form.tags}
      suggest={suggest('tags')}
    />
    <LanguagesInput
      bind:this={languages}
      library={original.library_id}
      label={$t('languages')}
      bind:values={form.languages}
    />

    <fieldset class="full">
      <legend>{$t('identifiers')}</legend>
      {#each form.identifiers as identifier, i (i)}
        <div class="identifier">
          <input
            bind:value={identifier.type}
            placeholder="isbn"
            aria-label={$t('identifier_type')}
          />
          <input bind:value={identifier.val} aria-label={$t('identifier_value')} />
          <button
            type="button"
            class="ghost"
            onclick={() => form.identifiers.splice(i, 1)}
            aria-label={`${$t('remove')} ${identifier.type}`}
          >
            ✕
          </button>
        </div>
      {/each}
      <button
        type="button"
        class="ghost"
        onclick={() => form.identifiers.push({ type: '', val: '' })}
      >
        ＋ {$t('add_identifier')}
      </button>
    </fieldset>

    <label class="full">
      {$t('comments')}
      <textarea rows="5" bind:value={form.comments}></textarea>
    </label>

    {#each columns as c, i (c.label)}
      {#if c.is_multiple}
        <ListInput bind:this={lists[3 + i]} label={c.name} bind:values={form.custom[c.label]} />
      {:else}
        <label class={c.datatype === 'comments' ? 'full' : ''}>
          {c.name}
          {#if c.datatype === 'comments'}
            <textarea
              rows="3"
              value={single(c.label)}
              oninput={(e) => setSingle(c.label, e.currentTarget.value)}></textarea>
          {:else if c.datatype === 'bool' || (c.datatype === 'enumeration' && c.choices)}
            <select
              value={single(c.label)}
              onchange={(e) => setSingle(c.label, e.currentTarget.value)}
            >
              <option value="">—</option>
              {#if c.datatype === 'bool'}
                <option value="1">{$t('yes')}</option>
                <option value="0">{$t('no')}</option>
              {:else}
                {#each new Set(c.choices) as choice (choice)}<option value={choice}>
                    {choice}
                  </option>{/each}
              {/if}
            </select>
          {:else if c.datatype === 'rating'}
            <input
              type="number"
              min="0"
              max="5"
              step="0.5"
              value={single(c.label) === '' ? '' : Number(single(c.label)) / 2}
              oninput={(e) => {
                const v = e.currentTarget.value;
                setSingle(c.label, v === '' ? '' : String(Math.round(Number(v) * 2)));
              }}
            />
          {:else}
            <input
              type={c.datatype === 'datetime'
                ? 'date'
                : c.datatype === 'int' || c.datatype === 'float'
                  ? 'number'
                  : 'text'}
              step={c.datatype === 'float' ? 'any' : undefined}
              value={single(c.label)}
              oninput={(e) => setSingle(c.label, e.currentTarget.value)}
            />
          {/if}
        </label>
      {/if}
    {/each}

    <div class="full cover-row">
      <label>
        {$t('replace_cover')}
        <input type="file" accept="image/*" onchange={pickCover} />
      </label>
      {#if coverUrl}<img src={coverUrl} alt={$t('new_cover')} />{/if}
    </div>

    {#if error}<p class="error full" role="alert">{error}</p>{/if}
    <div class="actions full">
      <button type="button" class="ghost" disabled={busy} onclick={onClose}>{$t('cancel')}</button>
      <button type="submit" disabled={busy || drawing}>
        {busy ? $t('saving_book') : $t('save')}
      </button>
    </div>
  </form>
</Modal>

<style>
  form {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--space-3) var(--space-4);
    align-items: start;
  }
  /* Native controls, such as the date picker, follow the theme. */
  :global(:root[data-theme='dark']) form {
    color-scheme: dark;
  }
  .full {
    grid-column: 1 / -1;
  }
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  form :global(input:not([type='file'])),
  select,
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
  fieldset {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--space-2);
    margin: 0;
    padding: 0;
    border: none;
  }
  legend {
    padding: 0 0 var(--space-1);
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .identifier {
    display: grid;
    grid-template-columns: 1fr 2fr auto;
    gap: var(--space-2);
    width: 100%;
  }
  .cover-row {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    flex-wrap: wrap;
  }
  .cover-row img {
    height: 6rem;
    border-radius: var(--radius-sm);
  }
  .error,
  .hint {
    margin: 0;
  }
  .hint {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  @media (max-width: 34rem) {
    form {
      grid-template-columns: 1fr;
    }
  }
</style>
