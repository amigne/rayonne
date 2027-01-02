<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { api, authBlob, type BookRecord } from '../lib/api';
  import { areSame, fromBase64, isSmall, toCover } from '../lib/cover-images';
  import { dropped } from '../lib/drop';
  import { explain, fill, locale, t } from '../lib/i18n';
  import Cover from './Cover.svelte';
  import { preferredLanguage } from './SourceChoice.svelte';

  // The images that can be the cover of a book. The one that is chosen is only sent when the
  // form is saved.
  let {
    book,
    cover = $bindable(),
    busy = $bindable(),
  }: {
    book: BookRecord;
    /** The new cover, or null to keep the present one. */
    cover: Blob | null;
    /** The image that was picked is not ready yet. */
    busy: boolean;
  } = $props();

  interface Choice {
    key: string;
    blob: Blob;
    url: string;
    /** Where it comes from. */
    label: string;
  }

  /** What the person brought takes the place of what they brought before. */
  const OWN = 'own';
  const uid = $props.id();

  let choices = $state.raw<Choice[]>([]);
  let chosen = $state('');
  /** Goes up each time that someone chooses. */
  let picks = 0;
  const sizes = new SvelteMap<string, [number, number]>();
  let reading = $state(true);
  let unread = $state(false);
  let searching = $state(false);
  let nothing = $state(false);
  let error = $state('');
  let address = $state('');
  let over = $state(false);
  const sources = $derived(book.sources.filter((source) => source.covers));

  let gone = false;
  onDestroy(() => {
    gone = true;
    for (const { url } of choices) URL.revokeObjectURL(url);
  });

  async function add(key: string, label: string, blob: Blob): Promise<void> {
    for (const choice of choices) {
      if (choice.key !== key && key !== OWN && (await areSame(choice.blob, blob))) return;
    }
    if (gone) return;
    const former = choices.find((choice) => choice.key === key);
    if (former) URL.revokeObjectURL(former.url);
    sizes.delete(key);
    const added = { key, label, blob, url: URL.createObjectURL(blob) };
    choices = [...choices.filter((choice) => choice.key !== key), added];
  }
  function choose(key: string): void {
    chosen = key;
    cover = choices.find((choice) => choice.key === key)?.blob ?? null;
  }

  /** Another image that is still coming no longer matters. */
  function pickShown(key: string): void {
    picks += 1;
    busy = false;
    choose(key);
  }

  onMount(async () => {
    try {
      const { images } = await api.coversInside(book.id);
      for (const [i, { format, places, image }] of images.entries()) {
        const label = places.map((place) => $fill($t(`cover_${place}`), { format })).join(' · ');
        await add(`inside-${i}`, label, fromBase64(image));
      }
    } catch {
      unread = true;
    }
    reading = false;
  });

  async function search(): Promise<void> {
    if (searching) return;
    searching = true;
    nothing = false;
    error = '';
    const own = book.languages.find((code) => /^[a-z]{3}$/.test(code));
    const usual = preferredLanguage(own, $locale);
    const language = usual === 'book' ? own! : usual;
    let found = 0;
    const answers = sources.map(async ({ id, name }) => {
      const { cover: path } = await api.proposals(book.id, id, language);
      if (!path) return;
      const image = await authBlob(`/books/${book.id}/proposals/covers/${path}`);
      await add(`source-${id}`, name, await toCover(image));
      found += 1;
    });
    const failed = (await Promise.allSettled(answers)).find((end) => end.status === 'rejected');
    if (failed && !found) error = $explain(failed.reason);
    nothing = !failed && !found;
    searching = false;
  }

  /** Shows an image that the person brings, and chooses it. */
  async function bring(image: () => Promise<Blob>, why: (e: unknown) => string): Promise<void> {
    error = '';
    const mine = ++picks;
    busy = true;
    try {
      const blob = await image();
      if (mine !== picks || gone) return;
      await add(OWN, $t('new_cover'), blob);
      choose(OWN);
    } catch (e) {
      if (mine === picks) error = why(e);
    } finally {
      if (mine === picks) busy = false;
    }
  }
  const pick = (file: Blob): Promise<void> =>
    bring(
      () => toCover(file),
      () => $t('cover_unreadable'),
    );
  async function fetchAddress(): Promise<void> {
    const wanted = address.trim();
    if (wanted) await bring(() => api.coverAt(book.id, wanted), $explain);
  }

  // Nothing of this reaches the page below, which would add a book or a file.
  function onDragOver(e: DragEvent): void {
    e.preventDefault();
    e.stopPropagation();
    over = true;
  }
  function onDrop(e: DragEvent): void {
    e.preventDefault();
    e.stopPropagation();
    over = false;
    const [file] = dropped(e.dataTransfer).files;
    // From another page, there may only be its address.
    const link = e.dataTransfer?.getData('text/uri-list').split('\n')[0].trim();
    if (file) void pick(file);
    else if (link) {
      address = link;
      void fetchAddress();
    }
  }

  function describe(key: string): string {
    const size = sizes.get(key);
    if (!size) return '';
    const small = isSmall(...size) ? ` (${$t('cover_small')})` : '';
    return `${size[0]} × ${size[1]}${small}`;
  }
</script>

<!-- Dropping is one of three ways. -->
<fieldset
  class={['full', over && 'over']}
  ondragover={onDragOver}
  ondragleave={(e) => {
    if (!(e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget))) {
      over = false;
    }
  }}
  ondrop={onDrop}
>
  <legend>{$t('cover_choice')}</legend>
  <div class="choices" aria-busy={reading || searching}>
    <label class="choice">
      <span class="image">
        <Cover
          bookId={book.id}
          hasCover={book.has_cover}
          alt=""
          title={book.title}
          by={book.authors.join(', ')}
        />
      </span>
      <span class="caption">
        <input type="radio" name={uid} checked={!chosen} onclick={() => pickShown('')} />
        <span>{$t('cover_current')}</span>
      </span>
    </label>
    {#each choices as { key, url, label } (key)}
      <label class="choice">
        <span class="image">
          <img
            src={url}
            alt=""
            onload={({ currentTarget: image }) =>
              sizes.set(key, [
                (image as HTMLImageElement).naturalWidth,
                (image as HTMLImageElement).naturalHeight,
              ])}
          />
        </span>
        <span class="caption">
          <input
            type="radio"
            name={uid}
            checked={chosen === key}
            aria-describedby={`${uid}-${key}`}
            onclick={() => pickShown(key)}
          />
          <span>{label}</span>
        </span>
        <span class="size" id={`${uid}-${key}`}>{describe(key)}</span>
      </label>
    {/each}
  </div>
  <p class="hint" role="status">
    {#if reading}{$t('cover_reading')}{:else if unread}{$t('cover_inside_failed')}{/if}
    {#if searching}{$t('cover_searching')}{:else if nothing}{$t('cover_not_found')}{/if}
  </p>

  <div class="ways">
    {#if sources.length}
      <button type="button" disabled={searching} onclick={search}>{$t('cover_search')}</button>
    {/if}
    <label>
      {$t('replace_cover')}
      <input
        type="file"
        accept="image/*"
        onchange={(e) => {
          const file = e.currentTarget.files?.[0];
          if (file) void pick(file);
        }}
      />
    </label>
    <div class="address">
      <label for={`${uid}-address`}>{$t('cover_address')}</label>
      <input
        id={`${uid}-address`}
        inputmode="url"
        autocomplete="off"
        placeholder="https://"
        bind:value={address}
        onkeydown={(e) => {
          if (e.key !== 'Enter') return;
          // It would save the form.
          e.preventDefault();
          void fetchAddress();
        }}
      />
      <button type="button" disabled={busy || !address.trim()} onclick={fetchAddress}>
        {$t('cover_address_use')}
      </button>
    </div>
  </div>
  <p class="hint">{$t('cover_drop')}</p>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</fieldset>

<style>
  fieldset {
    grid-column: 1 / -1;
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    min-width: 0;
    margin: 0;
    padding: var(--space-3);
    border: 1px dashed var(--line);
    border-radius: var(--radius-sm);
    font-size: var(--text-sm);
  }
  .over {
    border-color: var(--accent);
    background: var(--accent-weak);
  }
  legend,
  label,
  .hint {
    color: var(--muted);
  }
  p {
    margin: 0;
  }
  p:empty {
    display: none;
  }
  .choices {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(7.5rem, 1fr));
    gap: var(--space-3);
  }
  .choice {
    display: flex;
    flex-direction: column;
    min-width: 0;
    gap: var(--space-1);
    padding: var(--space-2);
    border: 2px solid transparent;
    border-radius: var(--radius-sm);
    cursor: pointer;
  }
  .choice:has(:checked) {
    border-color: var(--accent);
  }
  .choice:has(:focus-visible) {
    outline: 2px solid var(--accent);
  }
  /* The tile shows it. */
  .choice input:focus-visible {
    outline: none;
    box-shadow: none;
  }
  .image {
    display: block;
    align-self: center;
    width: 6rem;
    height: 9rem;
  }
  /* The present cover too, which is cut elsewhere. */
  .image :global(:is(img, .cover)) {
    display: block;
    box-sizing: border-box;
    width: 100%;
    height: 100%;
    object-fit: contain;
  }
  .image :global(.cover--empty) {
    display: flex;
  }
  .caption {
    display: flex;
    align-items: flex-start;
    gap: var(--space-1);
    color: var(--ink);
  }
  .caption span {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .ways {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--space-3);
  }
  .ways label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
  }
  .ways input[type='file'] {
    max-width: 100%;
  }
  .address {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--space-2);
    flex: 1 1 18rem;
  }
  .address label {
    flex-basis: 100%;
  }
  .address input {
    flex: 1;
    min-width: 0;
  }
</style>
