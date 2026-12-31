<script lang="ts">
  import { api, type ModuleDescription, type ModuleSetup } from '../lib/api';
  import { fieldNames } from '../lib/completion';
  import { explain, fill, languageName, locale, t } from '../lib/i18n';
  import { loadModules } from '../lib/modules';
  import { follow } from '../lib/unsaved.svelte';
  import SecretField from './SecretField.svelte';

  // The programs that find books in other catalogues. Each is tried before it is saved.
  let all = $state.raw<ModuleSetup[] | null>(null);
  /** The one in the form: a new one without `id`. */
  let draft = $state<{ id?: string; url: string; key: string; hadKey: boolean } | null>(null);
  let enabled = $state(true);
  let completes = $state(false);
  let tried = $state.raw<ModuleDescription | null>(null);
  let removing = $state<string | null>(null);
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const typed = follow(() => [draft?.url ?? '', draft?.key ?? '', enabled, completes]);

  $effect(() => {
    api
      .adminGetModules()
      .then(({ modules }) => (all = modules))
      .catch((e) => (error = $explain(e)));
  });

  function edit(module?: ModuleSetup): void {
    draft = {
      id: module?.id,
      url: module?.url ?? '',
      key: '',
      hadKey: module?.key_set ?? false,
    };
    enabled = module?.enabled ?? true;
    completes = module?.completes ?? false;
    tried = module?.description ?? null;
    removing = null;
    saved = false;
    error = '';
    typed.saved();
  }

  function close(): void {
    draft = null;
    enabled = true;
    completes = false;
    error = '';
    typed.saved();
  }

  async function run(action: () => Promise<void>): Promise<void> {
    busy = true;
    saved = false;
    error = '';
    try {
      await action();
    } catch (e) {
      error = $explain(e);
    }
    busy = false;
  }

  const address = () => ({
    url: draft!.url,
    ...((draft!.key || !draft!.id) && { key: draft!.key }),
  });

  function test(): Promise<void> {
    tried = null;
    return run(async () => {
      tried = await api.adminTestModule({ ...address(), id: draft!.id });
      if (!tried.may_be_kept) completes = false;
    });
  }

  function save(e: Event): Promise<void> {
    e.preventDefault();
    return run(async () => {
      const { id, url, key } = draft!;
      const old = all?.find((module) => module.id === id);
      // One that is out of order can still be turned off.
      const isMoved = url !== old?.url || key;
      const what = { ...(isMoved && address()), enabled, completes };
      const now = id ? await api.adminChangeModule(id, what) : await api.adminAddModule(what);
      all = now.modules;
      close();
      saved = true;
      await loadModules().catch(() => {});
    });
  }

  function remove(id: string): Promise<void> {
    return run(async () => {
      all = (await api.adminRemoveModule(id)).modules;
      removing = null;
      if (draft?.id === id) close();
    });
  }
</script>

{#snippet described(it: ModuleDescription)}
  <p class="muted">
    {$t('module_types')}
    {it.types.map((type) => $t(`type_${type}`)).join(', ')}.
    {$t('module_fields')}
    {$fieldNames(it.fields)}.
    {#if it.languages.length}
      {$t('module_languages')}
      {it.languages.map((code) => languageName(code, $locale)).join(', ')}.
    {/if}
    {$t(it.may_be_kept ? 'module_kept' : 'module_not_kept')}
  </p>
{/snippet}

<h3>{$t('modules')}</h3>
<p class="muted">{$t('modules_hint')}</p>
{#if all}
  <ul>
    {#each all as module (module.id)}
      {const name = $derived(module.description.name)}
      <li>
        <div class="line">
          <strong>{name}</strong>
          <span class="muted">
            {module.url}{module.enabled ? '' : ` · ${$t('module_off')}`}{module.enabled &&
            module.completes
              ? ` · ${$t('module_automatic')}`
              : ''}
          </span>
          <button
            type="button"
            class="ghost"
            aria-label="{$t('module_change')} {name}"
            onclick={() => edit(module)}
            disabled={busy}
          >
            {$t('module_change')}
          </button>
          <button
            type="button"
            class="ghost"
            aria-label="{$t('module_remove')} {name}"
            title={$t('module_remove')}
            onclick={() => (removing = module.id)}
            disabled={busy}
          >
            ×
          </button>
        </div>
        {#if removing === module.id}
          <div class="line" role="group" aria-label={$t('module_remove')}>
            <span>{$fill($t('module_remove_sure'), { name })}</span>
            <button type="button" class="danger" onclick={() => remove(module.id)} disabled={busy}>
              {$t('module_remove')}
            </button>
            <button type="button" onclick={() => (removing = null)}>{$t('cancel')}</button>
          </div>
        {/if}
      </li>
    {:else}
      <li class="muted">{$t('modules_none')}</li>
    {/each}
  </ul>
  {#if draft}
    <form onsubmit={save}>
      <label>
        <span>{$t('module_url')}</span>
        <input
          type="url"
          bind:value={draft.url}
          oninput={() => (tried = null)}
          required
          maxlength="500"
          placeholder="http://catalogue:8090"
        />
      </label>
      <SecretField label={$t('module_key')} saved={draft.hadKey} bind:value={draft.key} />
      <div role="status">
        {#if tried}
          <p>{$t('module_works')} <strong>{tried.name}</strong></p>
          {@render described(tried)}
        {/if}
      </div>
      <label class="check">
        <input type="checkbox" bind:checked={enabled} />
        {$t('module_enabled')}
      </label>
      <label class="check">
        <input
          type="checkbox"
          bind:checked={completes}
          disabled={tried !== null && !tried.may_be_kept}
        />
        {$t('module_completes')}
      </label>
      <div class="line">
        <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
        <button type="button" onclick={test} disabled={busy || !draft.url}>
          {$t('module_test')}
        </button>
        <button type="button" class="ghost" onclick={close}>{$t('cancel')}</button>
      </div>
    </form>
  {:else}
    <div class="line">
      <button type="button" onclick={() => edit()} disabled={busy}>{$t('module_add')}</button>
      <span role="status">{saved ? $t('saved') : ''}</span>
    </div>
  {/if}
{/if}
{#if error}<p class="error" role="alert">{error}</p>{/if}

<style>
  h3 {
    margin: var(--space-4) 0 0;
  }
  p {
    margin: 0;
    max-width: 40rem;
  }
  ul {
    max-width: 40rem;
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: var(--space-2) 0;
    border-bottom: 1px solid var(--line);
  }
  form,
  label {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
    max-width: 26rem;
  }
  label {
    gap: var(--space-1);
  }
  .check {
    flex-direction: row;
    align-items: center;
    gap: var(--space-2);
  }
  .line {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
  .muted {
    font-size: var(--text-sm);
    color: var(--muted);
    overflow-wrap: anywhere;
  }
  .line .muted {
    flex: 1 1 12rem;
  }
</style>
