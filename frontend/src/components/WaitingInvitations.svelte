<script lang="ts">
  import { api, type Invitation } from '../lib/api';
  import { explain, locale, t } from '../lib/i18n';
  import { tellLate } from '../lib/late';
  import Modal from './Modal.svelte';

  // The invitations that nobody has accepted yet, and the way to take them back.
  let invitations = $state<Invitation[] | null>(null);
  let cancelling = $state<Invitation | null>(null);
  let busy = $state(false);
  let error = $state('');
  let refusal = $state('');

  const day = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium' }));

  async function load(): Promise<void> {
    error = '';
    try {
      invitations = (await api.waitingInvitations()).invitations;
    } catch (e) {
      error = $explain(e);
    }
  }
  $effect(() => void load());

  /** What the person will be able to do. */
  function rights(invitation: Invitation): string {
    const { is_global_admin, library, role, can_download } = invitation;
    const access = role
      ? [library ?? $t('invited_other_library'), $t(`role_${role}`)]
      : [$t('invited_nothing')];
    if (is_global_admin) access.unshift($t('global_admin'));
    if (role && can_download) access.push($t('can_download'));
    return access.join(' · ');
  }

  function origin({ invited_by, expires_at }: Invitation): string {
    const until = `${$t('invited_until')} ${day.format(new Date(expires_at))}`;
    return invited_by ? `${$t('invited_by')} ${invited_by} · ${until}` : until;
  }

  function ask(invitation: Invitation): void {
    refusal = '';
    cancelling = invitation;
  }

  async function cancel(): Promise<void> {
    const asked = cancelling;
    if (!asked) return;
    busy = true;
    refusal = '';
    try {
      await api.cancelInvitation(asked.id);
      if (cancelling === asked) cancelling = null;
    } catch (e) {
      const why = $explain(e);
      // The question can be closed when the answer is late.
      if (cancelling === asked) refusal = why;
      else tellLate(`${$t('invitation_cancel')} ${asked.email}`, why);
    }
    busy = false;
    // Also after a refusal: it may have been accepted meanwhile.
    await load();
  }
</script>

<h3>{$t('waiting_invitations')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if invitations?.length}
  <ul aria-label={$t('waiting_invitations')}>
    {#each invitations as invitation (invitation.id)}
      <li>
        <div class="what">
          <strong>{invitation.email}</strong>
          <span>{rights(invitation)}</span>
          <span class="muted">{origin(invitation)}</span>
          {#if !invitation.works}<span class="muted">{$t('invitation_works_not')}</span>{/if}
        </div>
        <button
          class="ghost"
          aria-label="{$t('invitation_cancel')} {invitation.email}"
          onclick={() => ask(invitation)}
        >
          {$t('cancel')}
        </button>
      </li>
    {/each}
  </ul>
{:else if invitations}
  <p class="muted">{$t('waiting_invitations_none')}</p>
{:else if !error}
  <p class="muted">{$t('loading')}</p>
{/if}

{#if cancelling}
  <Modal title={$t('invitation_cancel')} onClose={() => (cancelling = null)} {busy}>
    <p>{$t('invitation_cancel_ask')} <strong>{cancelling.email}</strong></p>
    {#if refusal}<p class="error" role="alert">{refusal}</p>{/if}
    <div class="actions">
      <button class="ghost" disabled={busy} onclick={() => (cancelling = null)}>
        {$t('invitation_keep')}
      </button>
      <button class="danger" disabled={busy} onclick={cancel}>
        {$t('invitation_cancel')}
      </button>
    </div>
  </Modal>
{/if}

<style>
  h3 {
    margin: var(--space-5) 0 0;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--space-3);
    padding: var(--space-2);
    border-bottom: 1px solid var(--line);
  }
  .what {
    display: flex;
    flex-direction: column;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
  }
</style>
