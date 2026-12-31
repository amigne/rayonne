<script lang="ts">
  import { api, type User } from '../lib/api';
  import { explain, locale, type Locale, setLocale, t } from '../lib/i18n';
  import { draft } from '../lib/unsaved.svelte';
  import ApiTokens from './ApiTokens.svelte';
  import HiddenSettings from './HiddenSettings.svelte';
  import Modal from './Modal.svelte';
  import PasswordSettings from './PasswordSettings.svelte';
  import PersonalExport from './PersonalExport.svelte';
  import SecondFactor from './SecondFactor.svelte';

  let { user, onUser, onClose }: { user: User; onUser: (user: User) => void; onClose: () => void } =
    $props();

  // svelte-ignore state_referenced_locally
  let name = $state(user.name ?? '');
  const edited = draft(() => name);
  let status = $state('');
  let error = $state('');

  async function saveName(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    status = '';
    error = '';
    try {
      const updated = await api.updateMe(name);
      name = updated.name ?? '';
      edited.saved();
      onUser(updated);
      status = $t('saved');
    } catch (err) {
      error = $explain(err);
    }
  }

  function pick(l: Locale): void {
    setLocale(l);
  }
</script>

<Modal title={$t('preferences')} {onClose} changed={edited.changed}>
  <div class="field">
    <span class="field__label" id="prefs-lang">{$t('language')}</span>
    <div class="segmented" role="group" aria-labelledby="prefs-lang">
      <button
        class={$locale === 'fr' ? 'active' : ''}
        aria-pressed={$locale === 'fr'}
        onclick={() => pick('fr')}
      >
        Français
      </button>
      <button
        class={$locale === 'en' ? 'active' : ''}
        aria-pressed={$locale === 'en'}
        onclick={() => pick('en')}
      >
        English
      </button>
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
  <HiddenSettings />
  <PersonalExport />
  <PasswordSettings email={user.email} />
  <SecondFactor />
  <ApiTokens email={user.email} />
</Modal>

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
