<script lang="ts">
  import type { Snippet } from 'svelte';
  import { focusables, keepFocus } from '../lib/focus';
  import { t } from '../lib/i18n';

  let {
    title,
    onClose,
    children,
    wide = false,
  }: { title: string; onClose: () => void; children: Snippet; wide?: boolean } = $props();

  let dialogEl = $state<HTMLDivElement>();

  // À l'ouverture : focus le premier élément du corps (sinon la croix) ;
  // au démontage : rend le focus à l'élément déclencheur.
  $effect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const body = dialogEl?.querySelector<HTMLElement>('.body');
    const target = (body && focusables(body)[0]) ?? focusables(dialogEl)[0];
    target?.focus();
    return () => previous?.focus();
  });

  function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
      return;
    }
    keepFocus(e, dialogEl);
  }
</script>

<svelte:window onkeydown={onKeydown} />

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="backdrop"
  onclick={(e) => {
    if (e.target === e.currentTarget) onClose();
  }}
>
  <div
    class={['dialog', wide && 'wide']}
    role="dialog"
    aria-modal="true"
    aria-label={title}
    bind:this={dialogEl}
  >
    <div class="head">
      <h2>{title}</h2>
      <button class="x" onclick={onClose} aria-label={$t('close')}>✕</button>
    </div>
    <div class="body">{@render children()}</div>
  </div>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 50;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-4);
    background: var(--scrim);
  }
  .dialog {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-width: 26rem;
    max-height: 100%;
    background: var(--surface);
    color: var(--ink);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow-lg);
    overflow: hidden;
  }
  .dialog.wide {
    max-width: 44rem;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border-bottom: 1px solid var(--line);
  }
  .head h2 {
    margin: 0;
    font-size: var(--text-lg);
  }
  .x {
    padding: var(--space-0) var(--space-2);
    background: transparent;
    border: none;
    color: var(--muted);
    font-size: var(--text-base);
    line-height: 1;
    cursor: pointer;
  }
  .body {
    padding: var(--space-4);
    overflow-y: auto;
  }
</style>
