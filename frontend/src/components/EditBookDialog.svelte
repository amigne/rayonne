<script lang="ts">
  import { api, type BookRecord } from '../lib/api';
  import { types } from '../lib/browse.svelte';
  import { explain, t, tFor } from '../lib/i18n';
  import {
    roles,
    setRole,
    setWithoutRole,
    withoutRole,
    type People,
    type Roles,
  } from '../lib/people';
  import ListInput from './ListInput.svelte';
  import Modal from './Modal.svelte';

  let { book, onClose, onSaved }: { book: BookRecord; onClose: () => void; onSaved: () => void } =
    $props();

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
      title: original.title,
      authors: [...original.authors],
      roles: Object.fromEntries(
        roles.map((role) => [role, [...(original.roles[role] ?? [])]]),
      ) as Roles,
      series: original.series ?? '',
      series_index: original.series_index as number | null,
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
  let coverUrl = $state('');
  let busy = $state(false);
  let error = $state('');
  let options = $state<Record<string, string[]>>({});
  let lists: ListInput[] = $state([]);
  let roleLists: ListInput[] = $state([]);

  $effect(() => () => URL.revokeObjectURL(coverUrl));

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

  /** Converts any image the browser can read to a JPEG of a reasonable size. */
  async function pickCover(e: Event): Promise<void> {
    const file = (e.currentTarget as HTMLInputElement).files?.[0];
    if (!file) return;
    error = '';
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
      if (!blob) throw new Error('unreadable image');
      URL.revokeObjectURL(coverUrl);
      cover = blob;
      coverUrl = URL.createObjectURL(blob);
    } catch {
      error = $t('cover_unreadable');
    }
  }

  /** Only the fields that changed, so that the others keep their exact value. */
  function changes(): Record<string, unknown> {
    const { custom: nowCustom, ...now } = $state.snapshot(form);
    const { custom: oldCustom, ...old } = before;
    const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
    const out: Record<string, unknown> = {};
    for (const key of Object.keys(now) as (keyof typeof now)[]) {
      if (!same(now[key], old[key])) out[key] = now[key];
    }
    if (out.series_index === null) out.series_index = 1;
    const custom = Object.entries(nowCustom).filter(([k, v]) => !same(v, oldCustom[k]));
    if (custom.length) out.custom = Object.fromEntries(custom);
    return out;
  }

  async function save(e: Event): Promise<void> {
    e.preventDefault();
    if (busy) return;
    [...lists, ...roleLists].forEach((l) => l?.commit());
    busy = true;
    error = '';
    try {
      const edit = changes();
      if (Object.keys(edit).length) await api.editBook(original.id, edit);
      if (cover) await api.replaceCover(original.id, cover);
      onSaved();
    } catch (err) {
      error = $explain(err);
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

<Modal title={$t('edit_metadata')} {onClose} wide>
  <form onsubmit={save}>
    <label>
      {$t('type')}
      <select bind:value={form.type}>
        {#each types as type (type)}<option value={type}>{$t(`type_${type}`)}</option>{/each}
      </select>
    </label>
    <label class="full">
      {$t('book_title')}
      <input bind:value={form.title} required />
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
    {:else}
      <div class="full">
        <ListInput
          bind:this={lists[0]}
          label={$t('authors')}
          bind:values={form.authors}
          suggest={suggest('authors')}
        />
      </div>
    {/if}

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
    <label>
      {$t('publisher')}
      <input
        bind:value={form.publisher}
        list="edit-publishers"
        oninput={() => suggestInto('publishers', form.publisher)}
        autocomplete="off"
      />
    </label>
    <label>
      {$t('published')}
      <input type="date" bind:value={form.pubdate} />
    </label>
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
    <ListInput bind:this={lists[2]} label={$t('languages')} bind:values={form.languages} />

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
                {#each c.choices as choice (choice)}<option value={choice}>{choice}</option>{/each}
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
      <button type="button" class="ghost" onclick={onClose}>{$t('cancel')}</button>
      <button type="submit" disabled={busy}>{busy ? $t('saving_book') : $t('save')}</button>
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
  .error {
    margin: 0;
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
