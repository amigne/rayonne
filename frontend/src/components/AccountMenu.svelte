<script lang="ts">
  import { t } from '../lib/i18n';
  import type { User } from '../lib/api';

  let {
    user,
    onLogout,
    onPreferences,
  }: {
    user: User;
    onLogout: () => void;
    onPreferences: () => void;
  } = $props();

  let open = $state(false);
  let rootEl = $state<HTMLDivElement>();
  let buttonEl = $state<HTMLButtonElement>();
  let menuEl = $state<HTMLDivElement>();

  // Initiale affichée dans la pastille (à défaut, « ? »).
  const initial = $derived((user.email.trim()[0] ?? '?').toUpperCase());

  function close(returnFocus = true): void {
    open = false;
    if (returnFocus) buttonEl?.focus();
  }

  function onDocPointer(e: PointerEvent): void {
    if (rootEl && !rootEl.contains(e.target as Node)) open = false;
  }

  // À l'ouverture : focus le premier élément du menu, ferme au clic extérieur.
  $effect(() => {
    if (!open) return;
    menuEl?.querySelector<HTMLElement>('[role="menuitem"]')?.focus();
    document.addEventListener('pointerdown', onDocPointer);
    return () => document.removeEventListener('pointerdown', onDocPointer);
  });

  function onMenuKeydown(e: KeyboardEvent): void {
    const items = Array.from(
      menuEl?.querySelectorAll<HTMLElement>('[role="menuitem"]') ?? [],
    );
    if (items.length === 0) return;
    const idx = items.indexOf(document.activeElement as HTMLElement);
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        items[(idx + 1) % items.length].focus();
        break;
      case 'ArrowUp':
        e.preventDefault();
        items[(idx - 1 + items.length) % items.length].focus();
        break;
      case 'Home':
        e.preventDefault();
        items[0].focus();
        break;
      case 'End':
        e.preventDefault();
        items[items.length - 1].focus();
        break;
      case 'Escape':
        e.preventDefault();
        close();
        break;
      case 'Tab':
        close(false);
        break;
    }
  }

  function choosePreferences(): void {
    close(false);
    onPreferences();
  }

  function chooseLogout(): void {
    close(false);
    onLogout();
  }
</script>

<div class="account" bind:this={rootEl}>
  <button
    class="avatar"
    bind:this={buttonEl}
    onclick={() => (open = !open)}
    aria-haspopup="menu"
    aria-expanded={open}
    aria-label={$t('account')}
    title={user.email}
  >
    <span aria-hidden="true">{initial}</span>
  </button>
  {#if open}
    <div class="menu">
      <span class="menu__email">{user.email}</span>
      <div
        class="menu__items"
        role="menu"
        tabindex="-1"
        aria-label={$t('account')}
        onkeydown={onMenuKeydown}
      >
        <button type="button" role="menuitem" onclick={choosePreferences}>
          {$t('preferences')}
        </button>
        <button type="button" role="menuitem" onclick={chooseLogout}>
          {$t('sign_out')}
        </button>
      </div>
    </div>
  {/if}
</div>
