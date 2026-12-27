<script lang="ts">
  import { api, type ImportView } from '../lib/api';
  import { fill, t } from '../lib/i18n';
  import { percent } from '../lib/imports';

  // Tells, away from the library, that an import goes on.
  let { except = '', onShow }: { except?: string; onShow: (libraryId: string) => void } = $props();

  let imports = $state.raw<ImportView[]>([]);
  const shown = $derived(imports.find((one) => one.library_id !== except));

  async function load(): Promise<void> {
    if (document.hidden) return;
    // Without an answer, what is known stays.
    imports = (await api.imports().catch(() => null))?.imports ?? imports;
  }
  $effect(() => {
    void except;
    void load();
    const timer = setInterval(load, 20_000);
    return () => clearInterval(timer);
  });

  const text = $derived(
    shown &&
      $fill($t(shown.state === 'needs_access' ? 'import_reminder_access' : 'import_reminder'), {
        library: shown.library,
        percent: percent(shown),
      }),
  );
</script>

{#if shown}
  <button class="reminder" title={text} aria-label={text} onclick={() => onShow(shown.library_id)}>
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <path d="M12 3v11M8 10l4 4 4-4M5 16v3a2 2 0 002 2h10a2 2 0 002-2v-3" />
    </svg>
    {shown.state === 'needs_access' ? '!' : `${percent(shown)}\u00a0%`}
  </button>
{/if}

<style>
  .reminder {
    display: inline-flex;
    align-items: center;
    gap: var(--space-1);
    padding-inline: var(--space-3);
    border-radius: var(--radius-pill);
    font-size: var(--text-sm);
    white-space: nowrap;
  }
  svg {
    flex: none;
    width: 1rem;
    height: 1rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
