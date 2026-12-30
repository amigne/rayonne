<script lang="ts">
  import { api } from '../lib/api';
  import type { Library } from '../lib/browse.svelte';
  import { explain, fill, locale, t } from '../lib/i18n';
  import { ENDS, endOf, PRESETS, presetOf } from '../lib/tokens';
  import type { ApiToken, End, Preset, Right } from '../lib/tokens';
  import type { SignIn } from '../lib/connect';
  import { holdDialog } from '../lib/unsaved.svelte';
  import CopyButton from './CopyButton.svelte';
  import TokenRights from './TokenRights.svelte';

  let { email }: { email: string } = $props();

  let tokens = $state<ApiToken[]>([]);
  let signIn = $state<SignIn>();
  let libraries = $state<Library[]>([]);
  let name = $state('');
  let rights = $state<Right[]>([...PRESETS.reader]);
  let chosen = $state<string[] | null>(null);
  let end = $state<End>('365');
  let lastDay = $state('');
  /** The one whose rights are being reduced, and what it keeps. */
  let reducing = $state('');
  let kept = $state<Right[]>([]);
  let keptLibraries = $state<string[] | null>(null);
  /** They are only shown once: those that were not copied stay when another is made. */
  let created = $state<{ id: string; name: string; token: string; copied: boolean }[]>([]);
  holdDialog(() =>
    created.some((token) => !token.copied) ? 'secret' : !!name.trim() && 'changes',
  );
  let revoking = $state('');
  let busy = $state(false);
  let error = $state('');

  const server = `${location.origin}/api/mcp`;
  const catalogue = `${location.origin}/api/opds`;
  const day = $derived(new Intl.DateTimeFormat($locale, { dateStyle: 'medium' }));

  async function act(action: () => Promise<void>): Promise<void> {
    busy = true;
    error = '';
    try {
      await action();
      const known = await api.tokens();
      tokens = known.tokens.filter((token) => !token.revoked);
      signIn = known.sign_in;
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }

  $effect(() => {
    act(async () => {
      libraries = (await api.libraries()).libraries;
    });
  });

  const nameOf = (id: string): string => libraries.find((l) => l.id === id)?.name ?? '';

  /** What a token can do and where, in words. */
  function summary(token: ApiToken): string {
    if (!token.rights) return $t('token_full');
    const words = token.rights.map((right) => $t(`token_right_${right}`));
    const places = token.libraries?.map(nameOf).filter(Boolean);
    return [words.join(', '), places && (places.join(', ') || $t('token_no_library'))]
      .filter(Boolean)
      .join(' · ');
  }

  function reduce(token: ApiToken): void {
    reducing = token.id;
    kept = [...(token.rights ?? [])];
    keptLibraries = token.libraries && [...token.libraries];
  }

  function keep(e: SubmitEvent): void {
    e.preventDefault();
    act(async () => {
      await api.reduceToken(reducing, { rights: kept, libraries: keptLibraries ?? undefined });
      reducing = '';
    });
  }

  function create(e: SubmitEvent): void {
    e.preventDefault();
    act(async () => {
      const expires_at = endOf(end, lastDay);
      const token = await api.createToken({ name, rights, libraries: chosen, expires_at });
      created = [...created.filter((former) => !former.copied), { ...token, copied: false }];
      name = '';
    });
  }

  function revoke(id: string): void {
    act(async () => {
      await api.revokeToken(id);
      created = created.filter((token) => token.id !== id);
      revoking = '';
    });
  }
</script>

<section aria-labelledby="api-tokens">
  <h3 id="api-tokens">{$t('tokens')}</h3>
  <p class="muted">{$t('tokens_hint')}</p>

  {#snippet list(shown: ApiToken[])}
    <ul>
      {#each shown as token (token.id)}
        <li>
          <div class="what">
            <span class="name">
              {token.name}
              {#if token.assistant}<span class="muted small">({token.assistant})</span>{/if}
            </span>
            <span class="muted small">
              {$t(token.assistant ? 'assistant_since' : 'token_created')}
              {day.format(new Date(token.created_at))} ·
              {#if token.last_used_at}
                {$t('token_used')} {day.format(new Date(token.last_used_at))}
              {:else}
                {$t('token_never_used')}
              {/if}
            </span>
            <span class="muted small">{summary(token)}</span>
            {#if token.expires_at}
              <span class={['small', token.ends_soon ? 'error' : 'muted']}>
                {$fill($t(token.ended ? 'token_ended' : 'token_ends'), {
                  date: day.format(new Date(token.expires_at)),
                })}
              </span>
            {/if}
            {#if !token.rights}<span class="small">{$t('token_full_hint')}</span>{/if}
          </div>
          {#if revoking === token.id}
            <button type="button" class="danger" disabled={busy} onclick={() => revoke(token.id)}>
              {$t(token.assistant ? 'assistant_disconnect_confirm' : 'token_revoke_confirm')}
            </button>
            <button type="button" onclick={() => (revoking = '')}>{$t('cancel')}</button>
          {:else}
            {#if !token.ended && reducing !== token.id}
              <button
                type="button"
                aria-label={`${$t('token_reduce')} ${token.name}`}
                onclick={() => reduce(token)}
              >
                {$t('token_reduce')}
              </button>
            {/if}
            <button
              type="button"
              aria-label={`${$t(token.assistant ? 'assistant_disconnect' : 'token_revoke')} ${token.name}`}
              onclick={() => (revoking = token.id)}
            >
              {$t(token.assistant ? 'assistant_disconnect' : 'token_revoke')}
            </button>
          {/if}
          {#if reducing === token.id}
            <form class="reduce" onsubmit={keep}>
              <p class="muted">{$t('token_reduce_hint')}</p>
              <TokenRights
                bind:rights={kept}
                bind:chosen={keptLibraries}
                libraries={libraries.filter((l) => token.libraries?.includes(l.id) ?? true)}
                allowed={token.rights ?? undefined}
              />
              <button type="submit" disabled={busy || !kept.length || keptLibraries?.length === 0}>
                {$t('save')}
              </button>
              <button type="button" onclick={() => (reducing = '')}>{$t('cancel')}</button>
            </form>
          {/if}
        </li>
      {/each}
    </ul>
  {/snippet}
  {#if tokens.some((token) => token.assistant)}
    <h4>{$t('assistants_connected')}</h4>
    {@render list(tokens.filter((token) => token.assistant))}
    <h4>{$t('tokens_created')}</h4>
  {/if}
  {#if tokens.some((token) => !token.assistant)}
    {@render list(tokens.filter((token) => !token.assistant))}
  {/if}

  {#each created as token (token.id)}
    <div class="new" role="status">
      <p>{$t('token_once')} <strong>{token.name}</strong></p>
      <code>{token.token}</code>
      <CopyButton text={token.token} onCopied={() => (token.copied = true)} />
    </div>
  {/each}

  <form onsubmit={create}>
    <label for="token-name">{$t('token_name')}</label>
    <input
      id="token-name"
      bind:value={name}
      maxlength="100"
      required
      placeholder={$t('token_example')}
    />
    <label for="token-preset">{$t('token_preset')}</label>
    <select
      id="token-preset"
      bind:value={
        () => presetOf(rights),
        (preset: Preset) => (rights = preset === 'own' ? rights : [...PRESETS[preset]])
      }
    >
      {#each ['read', 'reader', 'assistant', 'manage'] as const as preset (preset)}
        <option value={preset}>{$t(`token_preset_${preset}`)}</option>
      {/each}
      <option value="own" disabled>{$t('token_preset_own')}</option>
    </select>
    <TokenRights bind:rights bind:chosen {libraries} />
    <label for="token-end">{$t('token_end')}</label>
    <div class="row">
      <select id="token-end" bind:value={end}>
        {#each ENDS as choice (choice)}
          <option value={choice}>{$t(`token_end_${choice}`)}</option>
        {/each}
      </select>
      {#if end === 'date'}
        <input type="date" bind:value={lastDay} required aria-label={$t('token_end_date')} />
      {/if}
    </div>
    <button type="submit" disabled={busy || !rights.length || chosen?.length === 0}>
      {$t('token_create')}
    </button>
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}

  <details>
    <summary>{$t('mcp')}</summary>
    <p>{$t('mcp_hint')}</p>
    {#if signIn}<p>{$t(signIn === 'on' ? 'mcp_how_sign_in' : 'mcp_how_token')}</p>{/if}
    {#if signIn === 'no_address'}<p class="muted">{$t('mcp_no_address')}</p>{/if}
    <dl>
      <dt>{$t('mcp_address')}</dt>
      <dd><code>{server}</code> <CopyButton text={server} /></dd>
    </dl>
    <p class="muted">{$t('mcp_privacy')}</p>
  </details>

  <details>
    <summary>{$t('opds')}</summary>
    <p>{$t('opds_hint')}</p>
    <dl>
      <dt>{$t('opds_address')}</dt>
      <dd><code>{catalogue}</code> <CopyButton text={catalogue} /></dd>
      <dt>{$t('opds_user')}</dt>
      <dd><code>{email}</code></dd>
      <dt>{$t('password')}</dt>
      <dd>{$t('opds_password')}</dd>
    </dl>
    <p class="muted">{$t('opds_rights')}</p>
  </details>
</section>

<style>
  section {
    margin-top: var(--space-4);
    padding-top: var(--space-4);
    border-top: 1px solid var(--line);
  }
  h3 {
    margin: 0 0 var(--space-2);
    font-size: var(--text-base);
  }
  h4 {
    margin: var(--space-2) 0 0;
    font-size: var(--text-sm);
  }
  p {
    margin: 0 0 var(--space-2);
  }
  ul {
    margin: 0 0 var(--space-3);
    padding: 0;
    list-style: none;
  }
  li,
  .row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  li {
    padding: var(--space-2) 0;
    border-bottom: 1px solid var(--line);
  }
  .what {
    display: flex;
    flex: 1 1 10rem;
    flex-direction: column;
    min-width: 0;
  }
  .name,
  code {
    overflow-wrap: anywhere;
  }
  .small {
    font-size: var(--text-sm);
  }
  .new {
    margin-bottom: var(--space-3);
    padding: var(--space-3);
    border: 1px solid var(--accent);
    border-radius: var(--radius-sm);
  }
  .new code {
    display: block;
    margin-bottom: var(--space-2);
    user-select: all;
  }
  input,
  select {
    flex: 1;
    min-width: 0;
  }
  form > input,
  form > select,
  .row {
    margin-bottom: var(--space-3);
  }
  .reduce {
    flex-basis: 100%;
  }
  details {
    margin-top: var(--space-3);
  }
  dt {
    color: var(--muted);
    font-size: var(--text-sm);
  }
  dd {
    margin: 0 0 var(--space-2);
  }
</style>
