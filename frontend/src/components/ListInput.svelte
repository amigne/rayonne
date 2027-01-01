<script lang="ts">
  import { t } from '../lib/i18n';
  import { holdDialog } from '../lib/unsaved.svelte';

  // A list of short values: Enter or a comma adds one, with optional suggestions.
  let {
    label,
    values = $bindable(),
    suggest,
    known = false,
    find,
    refusal,
    disabled = false,
  }: {
    label: string;
    values: string[];
    suggest?: (text: string) => Promise<string[]>;
    /** Only takes values that are suggested. */
    known?: boolean;
    /** The known value that a text means, even if it is written in another way. */
    find?: (text: string) => string | undefined;
    /** What to say of a text that is not a known value. */
    refusal?: string;
    /** Nothing can be added for now. */
    disabled?: boolean;
  } = $props();

  const id = $props.id();
  let text = $state('');
  holdDialog(() => !!text.trim() && 'changes');
  let options = $state<string[]>([]);
  let refused = $state(false);
  let timer: ReturnType<typeof setTimeout> | undefined;

  /** Adds the text being typed, if any. False if it cannot be: it stays there. */
  export function commit(): boolean {
    const typed = text.trim();
    const value =
      !known || options.includes(typed) || values.includes(typed) ? typed : find?.(typed);
    if (value === undefined) {
      refused = typed !== '';
      return !refused;
    }
    add(value);
    return true;
  }

  /** Adds the suggestion that is the nearest to the text. */
  async function choose(): Promise<void> {
    const typed = text.trim();
    if (!suggest || !typed) return;
    const found = await suggest(typed).catch(() => []);
    if (text.trim() !== typed) return;
    const same = (v: string) => v.toLowerCase() === typed.toLowerCase();
    const value = find?.(typed) ?? found.find(same) ?? found[0];
    if (value) add(value);
    else refused = true;
  }

  function add(value: string): void {
    clearTimeout(timer);
    if (value && !values.includes(value)) values = [...values, value];
    text = '';
    options = [];
    refused = false;
  }

  /** Shows what is most used before anything is typed. */
  async function onFocus(): Promise<void> {
    if (!find || !suggest || text) return;
    const found = await suggest('').catch(() => []);
    if (!text) options = found.filter((v) => !values.includes(v));
  }

  function onInput(e: Event): void {
    refused = false;
    // Letters typed one by one can be the start of a longer value.
    const typing = /^(insertText|insertComposition|delete)/.test((e as InputEvent).inputType ?? '');
    if (options.includes(text) && !typing) {
      commit();
      return;
    }
    clearTimeout(timer);
    const typed = text.trim();
    if (!suggest || !typed) {
      options = [];
      return;
    }
    timer = setTimeout(async () => {
      const found = await suggest(typed).catch(() => []);
      if (text.trim() !== typed) return;
      options = found.filter((v) => !values.includes(v));
      // The field was left before its suggestions came.
      if (refused && options.includes(typed)) add(typed);
    }, 200);
  }

  let pressed = false;
  let left = false;
  /** Not during a click: the new value would move the button away from the pointer. */
  function onBlur(): void {
    if (pressed) left = true;
    else commit();
  }
  function onRelease(): void {
    pressed = false;
    if (!left) return;
    left = false;
    // The click comes first.
    setTimeout(commit);
  }

  function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'Enter') {
      // Never submits the form: picking a suggestion already empties the input.
      e.preventDefault();
      if (known) void choose();
      else commit();
    } else if (e.key === 'Backspace' && !text) {
      values = values.slice(0, -1);
    }
  }
</script>

<svelte:window
  onpointerdowncapture={() => (pressed = true)}
  onpointerupcapture={onRelease}
  onpointercancelcapture={onRelease}
/>

<div class="field">
  <label for={id}>{label}</label>
  {#if values.length}
    <ul>
      {#each new Set(values) as value (value)}
        <li>
          {value}
          <button
            type="button"
            onclick={() => (values = values.filter((v) => v !== value))}
            aria-label={`${$t('remove')} ${value}`}
          >
            ✕
          </button>
        </li>
      {/each}
    </ul>
  {/if}
  <input
    {id}
    list={`${id}-options`}
    bind:value={text}
    {disabled}
    oninput={onInput}
    onkeydown={onKeydown}
    onfocus={onFocus}
    onblur={onBlur}
    aria-invalid={refusal && refused ? 'true' : undefined}
    aria-describedby={refusal && refused ? `${id}-refusal` : undefined}
    placeholder={$t('add_value')}
    autocomplete="off"
  />
  <datalist id={`${id}-options`}>
    {#each options as option (option)}<option value={option}></option>{/each}
  </datalist>
  {#if refusal && refused}<p id={`${id}-refusal`} role="alert">{refusal}</p>{/if}
</div>

<style>
  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    min-width: 0;
  }
  label {
    font-size: var(--text-sm);
    color: var(--muted);
  }
  ul {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-1);
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    max-width: 100%;
    padding: 0 var(--space-1) 0 var(--space-2);
    border-radius: var(--radius-pill);
    background: var(--accent-weak);
    font-size: var(--text-sm);
    overflow-wrap: anywhere;
  }
  p {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--danger);
  }
  li button {
    padding: var(--space-1);
    border: none;
    background: none;
    color: var(--muted);
    font-size: var(--text-xs);
  }
</style>
