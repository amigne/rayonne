<script lang="ts">
  import { untrack } from 'svelte';
  import { api, ApiError, type Account, type Deletion, type PasswordLink } from '../lib/api';
  import { countBooks, explain, fill, t } from '../lib/i18n';
  import { presence, tellLate } from '../lib/late';
  import { draft } from '../lib/unsaved.svelte';
  import CopyButton from './CopyButton.svelte';
  import Modal from './Modal.svelte';
  import Question from './Question.svelte';

  let {
    account,
    own,
    onClose,
    onChanged,
  }: {
    account: Account;
    /** The account of the person who is here: they cannot shut themselves out. */
    own: boolean;
    onClose: () => void;
    /** Whether this dialog is still there, with the account as it is now if its form still has
     * changes to save. */
    onChanged: (isHere: boolean, now?: Account) => void;
  } = $props();

  // An answer can come once this dialog is closed, or another one is open.
  const { id, email: address } = untrack(() => account);

  let email = $state(untrack(() => account.email));
  let name = $state(untrack(() => account.name ?? ''));
  let admin = $state(untrack(() => account.is_global_admin));
  /** The account as this form had it. */
  let before = untrack(() => account);
  const edited = draft(() => [email, name, admin]);
  let deletion = $state<Deletion | null>(null);
  let link = $state<PasswordLink | null>(null);
  let copied = $state('');
  const here = presence();
  let busy = $state(false);
  /** Libraries that only this account manages, before it is deactivated. */
  let alone = $state<string[]>([]);
  /** A link that was not copied would be lost with the dialog. */
  const isShown = $derived(!!link && !link.email_sent && copied !== link.link);
  let error = $state('');

  async function run(action: () => Promise<unknown>): Promise<void> {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await action();
    } catch (e) {
      error = $explain(e);
      if (here.gone) tellLate(address, error);
    }
    busy = false;
  }

  async function change(changes: Partial<Account>): Promise<void> {
    await run(async () => {
      if (Object.keys(changes).length) await api.changeAccount(id, changes);
      const was = before.email;
      before = { ...before, ...changes };
      // The server forgets the links that were sent to the former address.
      if (changes.email && changes.email.toLowerCase() !== was.toLowerCase()) link = null;
      edited.saved();
      onChanged(!here.gone, isShown ? { ...account, ...changes } : undefined);
    });
  }

  /** Deactivates it, unless this would leave libraries that nobody can manage: it asks first. */
  async function deactivate(): Promise<void> {
    await run(async () => {
      const { libraries, unmanaged } = await api.accountDeletion(id);
      alone = [...libraries.map(({ name }) => name), ...unmanaged];
    });
    if (!error && !alone.length && !here.gone) await activate(false);
  }

  async function activate(active: boolean): Promise<void> {
    await run(async () => {
      await api.changeAccount(id, { active });
      // Nor can one be used without the account.
      if (!active) link = null;
      onChanged(!here.gone, edited.changed || isShown ? { ...account, active } : undefined);
    });
  }

  function save(e: Event): void {
    e.preventDefault();
    // Only what was changed here: the rest can have been changed elsewhere meanwhile.
    change({
      ...(email.trim() !== before.email && { email: email.trim() }),
      ...(name.trim() !== (before.name ?? '') && { name: name.trim() }),
      ...(admin !== before.is_global_admin && { is_global_admin: admin }),
    });
  }

  async function show(): Promise<void> {
    deletion = await api.accountDeletion(id);
  }

  async function remove(): Promise<void> {
    if (!deletion) return;
    const { confirmation } = deletion;
    await run(async () => {
      try {
        await api.deleteAccount(id, confirmation);
      } catch (e) {
        // To decide again, with what would be deleted now.
        if (e instanceof ApiError && e.code === 'deletion_changed') await show();
        throw e;
      }
      onChanged(!here.gone);
    });
  }
</script>

<Modal
  title={$t(deletion ? 'account_delete' : 'account_edit')}
  {onClose}
  {busy}
  changed={edited.changed}
  secret={isShown}
>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#if deletion}
    <p>{$t('account_delete_warning')} <strong>{account.email}</strong></p>
    {#if deletion.libraries.length}
      <p>{$t('account_delete_libraries')}</p>
      <ul>
        {#each deletion.libraries as library (library.id)}
          <li>
            <strong>{library.name}</strong> ({$countBooks(library.books)})
            <div class="muted">
              {#if library.people.length}
                {$t('account_delete_people')} {library.people.join(', ')}
              {:else}
                {$t('account_delete_nobody')}
              {/if}
            </div>
          </li>
        {/each}
      </ul>
      <p class="muted">{$t('account_delete_tip')}</p>
    {:else}
      <p>{$t('account_delete_no_library')}</p>
    {/if}
    {#if deletion.unmanaged.length}
      <p>{$t('account_delete_unmanaged')} <strong>{deletion.unmanaged.join(', ')}</strong></p>
    {/if}
    <div class="actions">
      <button class="ghost" disabled={busy} onclick={() => (deletion = null)}>
        {$t('cancel')}
      </button>
      <button class="danger" disabled={busy} onclick={remove}>
        {$t('account_delete')}
      </button>
    </div>
  {:else}
    <form onsubmit={save}>
      <label>
        <span>{$t('account_email')}</span>
        <input type="email" bind:value={email} required autocomplete="off" />
      </label>
      <label>
        <span>{$t('account_name')}</span>
        <input bind:value={name} maxlength="100" autocomplete="off" />
      </label>
      <label class="check">
        <input type="checkbox" bind:checked={admin} disabled={own} />
        {$t('global_admin')}
      </label>
      <div class="actions">
        <button type="submit" class="primary" disabled={busy || !email.trim()}>{$t('save')}</button>
      </div>
    </form>
    {#if !own}
      {#if account.active || isShown}
        <hr />
        <p class="muted">{$t('password_link_hint')}</p>
        {#if link}
          <p role="status">
            {#if link.email_failed}{$t('email_failed')}{/if}
            {$fill($t(link.email_sent ? 'password_link_sent' : 'password_link_made'), {
              hours: link.hours,
            })}
            <code>{link.link}</code>
          </p>
        {/if}
        <div class="actions">
          {#if link}
            {#key link.link}
              <CopyButton text={link.link} onCopied={() => (copied = link?.link ?? '')} />
            {/key}
          {/if}
          <button
            disabled={busy || !account.active}
            onclick={() => run(async () => (link = await api.givePasswordLink(id)))}
          >
            {$t('password_link')}
          </button>
        </div>
      {/if}
      <hr />
      <p class="muted">{$t('account_deactivate_hint')}</p>
      <div class="actions">
        <button disabled={busy} onclick={() => (account.active ? deactivate() : activate(true))}>
          {$t(account.active ? 'account_deactivate' : 'account_activate')}
        </button>
        <button class="danger ghost" disabled={busy} onclick={() => run(show)}>
          {$t('account_delete')}…
        </button>
      </div>
    {/if}
  {/if}
</Modal>

{#if alone.length}
  <Question
    title={$t('account_deactivate')}
    action={$t('account_deactivate')}
    onYes={() => void activate(false)}
    onClose={() => (alone = [])}
  >
    {$t('account_deactivate_unmanaged')} <strong>{alone.join(', ')}</strong>
  </Question>
{/if}

<style>
  form {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-1);
  }
  .check {
    flex-direction: row;
    align-items: center;
    gap: var(--space-2);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--space-2);
  }
  hr {
    margin: var(--space-4) 0;
    border: 0;
    border-top: 1px solid var(--line);
  }
  code {
    word-break: break-all;
  }
  li {
    margin-bottom: var(--space-2);
    overflow-wrap: anywhere;
  }
</style>
