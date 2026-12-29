<script lang="ts">
  import { untrack, type Snippet } from 'svelte';
  import { dialogs } from '../lib/dialogs.svelte';
  import { focusables, keepFocus } from '../lib/focus';
  import { t } from '../lib/i18n';
  import { holdPage, holdView, losses } from '../lib/unsaved.svelte';
  import Modal from './Modal.svelte';

  let {
    title,
    onClose,
    children,
    wide = false,
    changed = false,
    secret = false,
    busy = false,
  }: {
    title: string;
    onClose: () => void;
    children: Snippet;
    wide?: boolean;
    /** Closing would lose changes: it asks first. */
    changed?: boolean;
    /** It shows something that will not be shown again: it asks first. */
    secret?: boolean;
    /** Its request is under way: it stays, to tell how that ends. */
    busy?: boolean;
  } = $props();

  /** After this time, a request may never end: the dialog can be closed again. */
  const LATE_MS = 30_000;

  const id = Symbol();
  const held = losses();
  const loss = $derived(
    secret || [...held.values()].includes('secret')
      ? 'secret'
      : (changed || held.size > 0) && 'changes',
  );
  holdView(() => loss === 'changes' && loss);
  holdPage(() => loss);
  let asking = $state(false);
  /** The button of the mouse went down beside the dialog, not in it. */
  let beside = false;

  let late = $state(false);
  $effect(() => {
    if (!busy) return;
    const timer = setTimeout(() => (late = true), LATE_MS);
    return () => {
      clearTimeout(timer);
      late = false;
    };
  });
  const stays = $derived(busy && !late);

  function close(): void {
    if (stays) return;
    if (loss) asking = true;
    else onClose();
  }

  $effect(() => {
    untrack(() => dialogs.add(id));
    return () => dialogs.remove(id);
  });

  let dialogEl = $state<HTMLDivElement>();

  // Opening moves the focus to the first element of the content, or else to the cross.
  // Closing gives it back.
  $effect(() => {
    const previous = document.activeElement as HTMLElement | null;
    const body = dialogEl?.querySelector<HTMLElement>('.body');
    const target = (body && focusables(body)[0]) ?? focusables(dialogEl)[0];
    target?.focus();
    return () => previous?.focus();
  });

  function onKeydown(e: KeyboardEvent): void {
    if (e.defaultPrevented || !dialogs.isLast(id)) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      close();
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
  onpointerdown={(e) => (beside = e.target === e.currentTarget)}
  onclick={(e) => {
    if (beside && e.target === e.currentTarget) close();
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
      <button class="x" onclick={close} disabled={stays} aria-label={$t('close')}>✕</button>
    </div>
    <div class="body">
      {#if late}<p class="error" role="alert">{$t('dialog_late')}</p>{/if}
      {@render children()}
    </div>
  </div>
</div>

{#if asking}
  <Modal
    title={$t(loss === 'secret' ? 'secret_shown' : 'unsaved')}
    onClose={() => (asking = false)}
  >
    <p>{$t(loss === 'secret' ? 'secret_shown_hint' : 'unsaved_hint')}</p>
    <div class="actions">
      <button onclick={() => (asking = false)}>{$t('unsaved_stay')}</button>
      <button class="danger" onclick={onClose}>
        {$t(loss === 'secret' ? 'secret_shown_close' : 'unsaved_discard')}
      </button>
    </div>
  </Modal>
{/if}

<style>
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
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
