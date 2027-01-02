<script lang="ts">
  import { api, type BookRecord } from '../lib/api';
  import { explain, locale, t } from '../lib/i18n';
  import { languageName } from '../lib/languages';
  import Modal from './Modal.svelte';
  import ProposalReview, { type State } from './ProposalReview.svelte';
  import Question from './Question.svelte';
  import SourceChoice, {
    answerLanguage,
    firstAsked,
    preferredLanguage,
  } from './SourceChoice.svelte';

  let {
    book,
    onClose,
    onSaved,
    onEdited,
  }: {
    book: BookRecord;
    onClose: () => void;
    onSaved: (id: string) => void;
    /** The book has changed, but its cover was refused. */
    onEdited: (id: string) => void;
  } = $props();

  // The dialog works on the book as it was when it opened.
  // svelte-ignore state_referenced_locally
  const original = book;
  const bookLanguage: string | undefined = original.languages.find((code) =>
    /^[a-z]{3}$/.test(code),
  );

  let language = $state(preferredLanguage(bookLanguage, $locale));
  let asked = $state<string[]>(firstAsked(original.sources, original.languages));
  let states = $state<Record<string, State>>({});
  // Answers to a former question are of no use.
  let round = $state(0);

  let saving = $state(false);
  let changed = $state(false);
  /** Searching again would lose what was chosen. */
  let sure = $state(false);

  const asking = $derived(Object.values(states).some((s) => s.asking));
  $effect(() => () => (round = -1));

  function search(e: Event): void {
    e.preventDefault();
    if (changed) sure = true;
    else ask();
  }
  function ask(): void {
    if (asking || !asked.length) return;
    round += 1;
    states = Object.fromEntries(asked.map((id) => [id, { asking: true }]));
    const code = answerLanguage(language, bookLanguage);
    for (const id of asked) void askOne(id, code, round);
  }

  async function askOne(id: string, code: string, mine: number): Promise<void> {
    try {
      const answer = await api.proposals(original.id, id, code);
      if (mine === round) states[id] = { asking: false, answer };
    } catch (err) {
      if (mine === round) states[id] = { asking: false, error: $explain(err) };
    }
  }
</script>

<Modal title={$t('src_complete')} {onClose} busy={saving} wide>
  <form class="ask" onsubmit={search}>
    <SourceChoice
      sources={original.sources}
      bind:asked
      bind:language
      bookLanguage={bookLanguage && $languageName(bookLanguage)}
      disabled={asking}
    />
    <button type="submit" disabled={asking || saving || !asked.length}>{$t('src_ask')}</button>
    <p class="note">
      {$t('src_sent')}
      {#if asked.includes('ai')}{$t('src_sent_ai')}{/if}
      {$t('src_not_saved')}
    </p>
  </form>

  {#key round}
    <ProposalReview
      book={original}
      sources={original.sources}
      {states}
      bind:saving
      bind:changed
      onSaved={() => onSaved(original.id)}
      onEdited={() => onEdited(original.id)}
    >
      {#snippet actions()}
        <button type="button" class="ghost" disabled={saving} onclick={onClose}>
          {$t('cancel')}
        </button>
      {/snippet}
    </ProposalReview>
  {/key}
</Modal>

{#if sure}
  <Question
    title={$t('unsaved')}
    action={$t('unsaved_discard')}
    onYes={ask}
    onClose={() => (sure = false)}
  >
    {$t('unsaved_hint')}
  </Question>
{/if}

<style>
  .ask {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--space-3);
  }
  .note {
    flex-basis: 100%;
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
</style>
