<script lang="ts">
  import type { Snippet } from 'svelte';
  import { t } from '../lib/i18n';

  let {
    title,
    onClose,
    children,
    wide = false,
  }: { title: string; onClose: () => void; children: Snippet; wide?: boolean } = $props();

  let dialogEl = $state<HTMLDivElement>();

  const FOCUSABLE =
    'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

  function focusables(): HTMLElement[] {
    return Array.from(dialogEl?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []).filter(
      (el) => !el.hasAttribute('disabled'),
    );
  }

  // À l'ouverture : focus le premier élément du corps (sinon la croix) ;
  // au démontage : rend le focus à l'élément déclencheur.
  $effect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const body = dialogEl?.querySelector('.body');
    const target = body?.querySelector<HTMLElement>(FOCUSABLE) ?? focusables()[0];
    target?.focus();
    return () => previous?.focus();
  });

  function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
      return;
    }
    if (e.key !== 'Tab') return;
    const items = focusables();
    if (items.length === 0) return;
    const first = items[0];
    const last = items[items.length - 1];
    if (e.shiftKey && document.activeElement === first) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && document.activeElement === last) {
      e.preventDefault();
      first.focus();
    }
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
  <div class={["dialog", wide && "wide"]} role="dialog" aria-modal="true" aria-label={title} bind:this={dialogEl}>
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
    padding: 1rem;
    background: rgba(0, 0, 0, 0.45);
  }
  .dialog {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-width: 26rem;
    max-height: 100%;
    background: var(--surface, #fff);
    color: var(--ink, inherit);
    border: 1px solid var(--line, #ddd);
    border-radius: 12px;
    box-shadow: 0 6px 20px rgba(0, 0, 0, 0.2);
    overflow: hidden;
  }
  .dialog.wide {
    max-width: 44rem;
  }
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    padding: 0.75rem 1rem;
    border-bottom: 1px solid var(--line, #ddd);
  }
  .head h2 {
    margin: 0;
    font-size: 1.1rem;
  }
  .x {
    padding: 0.2rem 0.4rem;
    background: transparent;
    border: none;
    color: var(--muted, #666);
    font-size: 1rem;
    line-height: 1;
    cursor: pointer;
  }
  .body {
    padding: 1rem;
    overflow-y: auto;
  }
</style>
