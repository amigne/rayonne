<script lang="ts">
  import { t } from '../lib/i18n';

  // A list of short values: Enter or a comma adds one, with optional suggestions.
  let {
    label,
    values = $bindable(),
    suggest,
    known = false,
  }: {
    label: string;
    values: string[];
    suggest?: (text: string) => Promise<string[]>;
    /** Only takes values that are suggested. */
    known?: boolean;
  } = $props();

  const id = $props.id();
  let text = $state('');
  let options = $state<string[]>([]);
  let timer: ReturnType<typeof setTimeout> | undefined;

  /** Adds the text being typed, if any. */
  export function commit(): void {
    if (!known || options.includes(text.trim())) add(text.trim());
  }

  /** Adds the suggestion that is the nearest to the text. */
  async function choose(): Promise<void> {
    const typed = text.trim();
    if (!suggest || !typed) return;
    const found = await suggest(typed).catch(() => []);
    if (text.trim() !== typed) return;
    const same = (v: string) => v.toLowerCase() === typed.toLowerCase();
    const value = found.find(same) ?? found[0];
    if (value) add(value);
  }

  function add(value: string): void {
    clearTimeout(timer);
    if (value && !values.includes(value)) values = [...values, value];
    text = '';
    options = [];
  }

  function onInput(): void {
    if (options.includes(text)) return commit();
    clearTimeout(timer);
    const typed = text.trim();
    if (!suggest || !typed) {
      options = [];
      return;
    }
    timer = setTimeout(async () => {
      const found = await suggest(typed).catch(() => []);
      if (text.trim() === typed) options = found.filter((v) => !values.includes(v));
    }, 200);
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

<div class="field">
  <label for={id}>{label}</label>
  {#if values.length}
    <ul>
      {#each values as value (value)}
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
    oninput={onInput}
    onkeydown={onKeydown}
    onblur={commit}
    placeholder={$t('add_value')}
    autocomplete="off"
  />
  <datalist id={`${id}-options`}>
    {#each options as option (option)}<option value={option}></option>{/each}
  </datalist>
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
  li button {
    padding: var(--space-1);
    border: none;
    background: none;
    color: var(--muted);
    font-size: var(--text-xs);
  }
</style>
