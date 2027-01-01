<script lang="ts" module>
  const LANGUAGES =
    'ar bg ca cs da de el en es et eu fi fr ga gl he hi hr hu id is it ja ko lt lv nb nl pl pt ro ru sk sl sr sv ta th tr uk vi zh'.split(
      ' ',
    );
  const KEY = 'rayonne_summary_language';

  /** The last choice: a code, or "book" for the language of each book. */
  export function preferredLanguage(bookLanguage: string | undefined, locale: string): string {
    const kept = localStorage.getItem(KEY) ?? '';
    return (kept === 'book' && bookLanguage) || LANGUAGES.includes(kept) ? kept : locale;
  }

  /** The sources to ask first about a book in these languages: a national library
   *  knows best the books of its own. */
  export function firstAsked(
    sources: { id: string; languages: string[] }[],
    languages: string[],
  ): string[] {
    const own = sources.filter(
      ({ languages: known }) =>
        !known.length || !languages.length || known.some((code) => languages.includes(code)),
    );
    return (own.length ? own : sources).map((source) => source.id);
  }

  /** The code of what was chosen, which is remembered. */
  export function answerLanguage(chosen: string, bookLanguage?: string): string {
    localStorage.setItem(KEY, chosen);
    return chosen === 'book' ? bookLanguage! : chosen;
  }
</script>

<script lang="ts">
  import { languageName, locale, t } from '../lib/i18n';

  let {
    sources,
    asked = $bindable(),
    language = $bindable(),
    bookLanguage,
    disabled,
  }: {
    sources: { id: string; name: string; server: string }[];
    asked: string[];
    language: string;
    /** Name of the language of the book, to offer it. */
    bookLanguage?: string;
    disabled: boolean;
  } = $props();

  const languages = $derived(
    LANGUAGES.map((code) => ({ code, name: languageName(code, $locale) })).sort((a, b) =>
      a.name.localeCompare(b.name, $locale),
    ),
  );
</script>

<div class="sources" role="group" aria-label={$t('src_sources')}>
  {#each sources as source (source.id)}
    <label>
      <input type="checkbox" bind:group={asked} value={source.id} {disabled} />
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
    <select bind:value={language} {disabled}>
      {#if bookLanguage}
        <option value="book">{$t('src_book_language')} ({bookLanguage})</option>
      {/if}
      {#each languages as { code, name } (code)}<option value={code}>{name}</option>{/each}
    </select>
  </label>
{/if}

<style>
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
  select {
    width: 100%;
    min-width: 0;
    box-sizing: border-box;
    font-size: var(--text-base);
  }
</style>
