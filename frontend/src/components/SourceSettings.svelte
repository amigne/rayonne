<script lang="ts">
  import { api, type SourceSettings } from '../lib/api';
  import { explain, fill, t } from '../lib/i18n';
  import { follow } from '../lib/unsaved.svelte';
  import SecretField from './SecretField.svelte';

  let settings = $state<SourceSettings | null>(null);
  const FREE = [
    ['open_library', 'Open Library'],
    ['bnf', 'Bibliothèque nationale de France'],
    ['dnb', 'Deutsche Nationalbibliothek'],
    ['bne', 'Biblioteca Nacional de España'],
    ['grand_comics', 'Grand Comics Database'],
    ['zdb', 'Zeitschriftendatenbank'],
    ['wikidata', 'Wikidata'],
  ] as const;
  type Free = (typeof FREE)[number][0];
  let on = $state<Free[]>([]);
  let key = $state('');
  let token = $state('');
  let busy = $state(false);
  let saved = $state(false);
  let error = $state('');
  const draft = follow(() => [[...on].sort(), key, token]);

  function show(s: SourceSettings): void {
    settings = s;
    on = FREE.map(([id]) => id).filter((id) => s[id]);
    key = '';
    token = '';
    draft.saved();
  }

  $effect(() => {
    api
      .adminGetSources()
      .then(show)
      .catch((e) => (error = $explain(e)));
  });

  /** Then shows what the server has, or only `keeps` what is typed. */
  async function change(what: Record<string, unknown>, keeps = false): Promise<void> {
    busy = true;
    saved = false;
    error = '';
    try {
      const now = await api.adminSetSources(what);
      if (keeps) settings = now;
      else show(now);
      saved = !keeps;
    } catch (err) {
      error = $explain(err);
    }
    busy = false;
  }

  function save(e: Event): void {
    e.preventDefault();
    void change({
      ...Object.fromEntries(FREE.map(([id]) => [id, on.includes(id)])),
      ...(token && { grand_comics_token: token }),
      ...(key && { google_books_key: key }),
    });
  }
</script>

<h3>{$t('src_settings')}</h3>
{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if settings}
  <form onsubmit={save}>
    <p class="muted">{$t('src_settings_hint')}</p>
    {#each FREE as [id, name] (id)}
      <label class="check">
        <input type="checkbox" bind:group={on} value={id} />
        {name}
      </label>
    {/each}
    <SecretField
      label={$t('src_comics_token')}
      saved={settings.grand_comics_token_set}
      bind:value={token}
    />
    <p class="muted">
      {$t('src_comics_token_hint')}
      {#if settings.grand_comics_quota}
        {const { left, most, hours } = $derived(settings.grand_comics_quota)}
        {$fill($t(hours === 1 ? 'src_comics_left_hour' : 'src_comics_left_day'), { left, most })}
      {/if}
    </p>
    <SecretField
      label={$t('src_google_key')}
      saved={settings.google_books_key_set}
      bind:value={key}
    />
    <p class="muted">{$t(settings.google_books ? 'src_google_on' : 'src_google_off')}</p>
    <div class="actions">
      <button type="submit" class="primary" disabled={busy}>{$t('save')}</button>
      {#if settings.grand_comics_token_set}
        <button
          type="button"
          class="ghost"
          onclick={() => change({ grand_comics_token: '' }, true)}
          disabled={busy}
        >
          {$t('src_comics_remove_token')}
        </button>
      {/if}
      {#if settings.google_books_key_set}
        <button
          type="button"
          class="ghost"
          onclick={() => change({ google_books_key: '' }, true)}
          disabled={busy}
        >
          {$t('ai_remove_key')}
        </button>
      {/if}
      <span role="status">{saved ? $t('saved') : ''}</span>
    </div>
  </form>
{/if}

<style>
  h3 {
    margin: var(--space-2) 0 0;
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
  .muted {
    margin: 0;
    font-size: var(--text-sm);
    color: var(--muted);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-2);
  }
</style>
