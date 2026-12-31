<script lang="ts">
  import { t } from '../lib/i18n';
  import type { User } from '../lib/api';
  import Menu from './Menu.svelte';

  let {
    user,
    onAdmin,
    onLogout,
    onPreferences,
    onShowHidden,
  }: {
    user: User;
    onAdmin: () => void;
    onLogout: () => void;
    onPreferences: () => void;
    onShowHidden: () => void;
  } = $props();

  // Initial in the round button, or a question mark.
  const initial = $derived((user.email.trim()[0] ?? '?').toUpperCase());

  const items = $derived([
    { label: $t('preferences'), run: onPreferences },
    // There for everyone: it does not tell who hides something.
    { label: $t('hidden_show'), run: onShowHidden },
    ...(user.is_global_admin ? [{ label: $t('admin'), run: onAdmin }] : []),
    { label: $t('sign_out'), run: onLogout },
  ]);
</script>

<Menu label={$t('account')} class="avatar" title={user.email} {items}>
  {#snippet trigger()}<span aria-hidden="true">{initial}</span>{/snippet}
  {#snippet header()}<span class="menu__email">{user.email}</span>{/snippet}
</Menu>
