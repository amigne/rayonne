<script lang="ts">
  import { t } from '../lib/i18n';
  import type { User } from '../lib/api';
  import Menu from './Menu.svelte';

  let {
    user,
    onAdmin,
    onLogout,
    onPreferences,
  }: {
    user: User;
    onAdmin: () => void;
    onLogout: () => void;
    onPreferences: () => void;
  } = $props();

  // Initiale affichée dans la pastille (à défaut, « ? »).
  const initial = $derived((user.email.trim()[0] ?? '?').toUpperCase());

  const items = $derived([
    { label: $t('preferences'), run: onPreferences },
    ...(user.is_global_admin ? [{ label: $t('admin'), run: onAdmin }] : []),
    { label: $t('sign_out'), run: onLogout },
  ]);
</script>

<Menu label={$t('account')} class="avatar" title={user.email} {items}>
  {#snippet trigger()}<span aria-hidden="true">{initial}</span>{/snippet}
  {#snippet header()}<span class="menu__email">{user.email}</span>{/snippet}
</Menu>
