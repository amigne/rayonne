<script lang="ts">
  import { t } from '../lib/i18n';

  // A key or a password that the server keeps. It only tells whether there is one:
  // the asterisks are not a value, and what is typed replaces the one it has.
  let {
    label,
    saved,
    value = $bindable(),
    required = false,
  }: {
    label: string;
    saved: boolean;
    value: string;
    required?: boolean;
  } = $props();

  const uid = $props.id();
</script>

<label>
  <span>{label} {saved ? '✓' : ''}</span>
  <input
    type="password"
    bind:value
    required={required && !saved}
    placeholder={saved ? '********' : ''}
    aria-describedby={saved ? `${uid}-saved` : undefined}
    autocomplete="new-password"
  />
</label>
<!-- Read out with the field: the asterisks may not be. -->
{#if saved}<span id="{uid}-saved" hidden>{$t('secret_saved')}</span>{/if}

<style>
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
    max-width: 26rem;
  }
  label span {
    font-size: var(--text-sm);
    color: var(--muted);
  }
</style>
