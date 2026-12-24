<script lang="ts">
  import { api, type User } from '../lib/api';
  import { t, locale, setLocale, type Locale } from '../lib/i18n';
  import PersonalExport from './PersonalExport.svelte';

  let {
    user,
    onUser,
    onClose,
  }: { user: User; onUser: (user: User) => void; onClose: () => void } = $props();

  // svelte-ignore state_referenced_locally
  let name = $state(user.name ?? '');
  let status = $state('');
  let error = $state('');

  async function saveName(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    status = '';
    error = '';
    try {
      const updated = await api.updateMe(name);
      name = updated.name ?? '';
      onUser(updated);
      status = $t('saved');
    } catch (err) {
      error = err instanceof Error ? err.message : $t('error_generic');
    }
  }

  let dialogEl = $state<HTMLDivElement>();

  const FOCUSABLE =
    'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])';

  function focusables(): HTMLElement[] {
    return Array.from(dialogEl?.querySelectorAll<HTMLElement>(FOCUSABLE) ?? []).filter(
      (el) => !el.hasAttribute('disabled'),
    );
  }

  // À l'ouverture : focus le premier élément ; au démontage : rend le focus.
  $effect(() => {
    const previous = document.activeElement as HTMLElement | null;
    focusables()[0]?.focus();
    return () => previous?.focus();
  });

  function onKeydown(e: KeyboardEvent): void {
    if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
      return;
    }
    if (e.key !== 'Tab') return;
    // Piège le focus dans le dialogue.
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

  function pick(l: Locale): void {
    setLocale(l);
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
    class="dialog"
    role="dialog"
    aria-modal="true"
    aria-labelledby="prefs-title"
    bind:this={dialogEl}
  >
    <div class="dialog__head">
      <h2 id="prefs-title">{$t('preferences')}</h2>
      <button class="ghost dialog__close" onclick={onClose} aria-label={$t('close')}>✕</button>
    </div>
    <div class="dialog__body">
      <div class="field">
        <span class="field__label" id="prefs-lang">{$t('language')}</span>
        <div class="segmented" role="group" aria-labelledby="prefs-lang">
          <button
            class={$locale === 'fr' ? 'active' : ''}
            aria-pressed={$locale === 'fr'}
            onclick={() => pick('fr')}>Français</button>
          <button
            class={$locale === 'en' ? 'active' : ''}
            aria-pressed={$locale === 'en'}
            onclick={() => pick('en')}>English</button>
        </div>
      </div>
      <form class="field" onsubmit={saveName}>
        <label class="field__label" for="prefs-name">{$t('display_name')}</label>
        <div class="name">
          <input id="prefs-name" bind:value={name} maxlength="100" aria-describedby="prefs-name-hint" />
          <button type="submit">{$t('save')}</button>
        </div>
        <span class="muted hint" id="prefs-name-hint">{$t('display_name_hint')}</span>
        <span class="muted" role="status">{status}</span>
        {#if error}<p class="error" role="alert">{error}</p>{/if}
      </form>
      <PersonalExport />
    </div>
  </div>
</div>

<style>
  form {
    margin-top: var(--space-4);
  }
  .name {
    display: flex;
    gap: var(--space-2);
  }
  .name input {
    flex: 1;
    min-width: 0;
  }
  .hint {
    font-size: var(--text-sm);
  }
</style>
