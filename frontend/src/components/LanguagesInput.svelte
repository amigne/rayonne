<script lang="ts">
  import { api } from '../lib/api';
  import { explain, locale, t } from '../lib/i18n';
  import {
    findLanguage,
    isLanguage,
    languageName,
    languagesReady,
    loadLanguages,
    suggestLanguages,
  } from '../lib/languages';
  import ListInput from './ListInput.svelte';

  // Languages of a document: codes, that people see and choose by name.
  let {
    library,
    label,
    values = $bindable(),
  }: {
    /** Its languages are suggested first. */
    library?: string;
    label: string;
    values: string[];
  } = $props();

  let input = $state<ListInput>();
  let used = $state.raw<string[]>([]);

  let error = $state('');
  loadLanguages().catch((e) => (error = $explain(e)));
  $effect(() => {
    if (!library) return;
    api.suggestions([library], 'languages', '').then(
      (r) => (used = r.values),
      () => {}, // All languages can still be chosen.
    );
  });

  /** Adds the text being typed. False if it is not a language: it stays there. */
  export function commit(): boolean {
    return input?.commit() ?? true;
  }

  function show(code: string): string {
    return $isLanguage(code) ? $languageName(code) : `${code} (${$t('language_unknown')})`;
  }
  function read(name: string): string | string[] {
    return values.find((code) => show(code) === name) ?? $findLanguage(name)?.code ?? [];
  }
</script>

<ListInput
  bind:this={input}
  {label}
  bind:values={() => values.map(show), (names) => (values = names.flatMap(read))}
  suggest={async (text) => $suggestLanguages(text, used).map((language) => language[$locale])}
  find={(text) => $findLanguage(text)?.[$locale]}
  refusal={$t('language_refused')}
  known
  disabled={!$languagesReady}
/>
{#if error}<p class="error" role="alert">{error}</p>{/if}
