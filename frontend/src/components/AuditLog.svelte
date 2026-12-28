<script lang="ts">
  import { untrack } from 'svelte';
  import { api, type AuditEntry } from '../lib/api';
  import { explain, locale, t } from '../lib/i18n';

  // Without a library, shows the whole log.
  let { libraryId }: { libraryId?: string } = $props();

  const FAMILIES = [
    'session',
    'account',
    'settings',
    'token',
    'assistant',
    'library',
    'member',
    'book',
    'batch',
  ];
  const OUTCOMES = ['success', 'refused', 'failed'];

  let entries = $state<AuditEntry[] | null>(null);
  let more = $state(false);
  let days = $state(0);
  let action = $state('');
  let outcome = $state('');
  let q = $state('');
  let busy = $state(false);
  let error = $state('');
  let latest = 0;

  async function load(next: boolean): Promise<void> {
    // Only the answer to the last request counts.
    const request = ++latest;
    busy = true;
    error = '';
    try {
      const before = next ? entries?.at(-1)?.id : undefined;
      const r = await api.audit(libraryId, { before, action, outcome, q: q.trim() });
      if (request !== latest) return;
      entries = next ? [...(entries ?? []), ...r.entries] : r.entries;
      more = r.more;
      days = r.retention_days;
    } catch (e) {
      if (request !== latest) return;
      error = $explain(e);
    }
    busy = false;
  }

  $effect(() => {
    void [libraryId, action, outcome, q];
    const timer = setTimeout(() => untrack(() => load(false)), 250);
    return () => clearTimeout(timer);
  });

  const when = $derived(
    new Intl.DateTimeFormat($locale, { dateStyle: 'medium', timeStyle: 'medium' }),
  );

  /** What someone loses. For the others, an absence says nothing. */
  const LOSSES = new Set(['active', 'global_admin']);

  /** Details as text. Values without a translation, such as counts, are kept. */
  function details(entry: AuditEntry): string {
    return Object.entries(entry.details)
      .filter(([key, value]) => value !== false || LOSSES.has(key))
      .map(([key, value]) => {
        if (value === false) return $t(`audit_no_${key}`);
        const label = $t(`audit_detail_${key}`);
        if (value === true) return label;
        const values = (Array.isArray(value) ? value : [value]).map((v) => {
          const name = `audit_value_${v}`;
          const text = $t(name);
          return text === name ? String(v) : text;
        });
        return `${label} ${values.join(key === 'names' ? ' ; ' : ', ')}`;
      })
      .join(' · ');
  }
</script>

<div class="filters">
  <select bind:value={action} aria-label={$t('audit_action')}>
    <option value="">{$t('audit_all_actions')}</option>
    {#each FAMILIES as family (family)}
      <option value={family}>{$t(`audit_family_${family}`)}</option>
    {/each}
  </select>
  <select bind:value={outcome} aria-label={$t('audit_outcome')}>
    <option value="">{$t('audit_all_outcomes')}</option>
    {#each OUTCOMES as o (o)}
      <option value={o}>{$t(`audit_outcome_${o}`)}</option>
    {/each}
  </select>
  <input
    type="search"
    bind:value={q}
    placeholder={$t('audit_search')}
    aria-label={$t('audit_search')}
  />
</div>

{#if error}<p class="error" role="alert">{error}</p>{/if}
{#if entries?.length === 0}
  <p class="muted">{$t('audit_empty')}</p>
{:else if entries}
  <ul>
    {#each entries as entry (entry.id)}
      <li>
        <div class="what">
          <strong>{$t(`audit_${entry.action}`)}</strong>
          {#if entry.outcome !== 'success'}
            <span class="outcome">{$t(`audit_outcome_${entry.outcome}`)}</span>
          {/if}
          {#if entry.target && entry.target !== entry.actor}<span>{entry.target}</span>{/if}
        </div>
        <div class="muted">
          {[
            when.format(new Date(entry.at)),
            entry.actor ?? $t(entry.action === 'book.complete' ? 'audit_server' : 'audit_nobody'),
            libraryId ? null : entry.library,
            details(entry),
          ]
            .filter(Boolean)
            .join(' · ')}
        </div>
      </li>
    {/each}
  </ul>
  {#if more}
    <button disabled={busy} onclick={() => load(true)}>{$t('audit_more')}</button>
  {/if}
{:else if !error}
  <p class="muted">{$t('loading')}</p>
{/if}
{#if days}
  <p class="muted">{$t('audit_retention').replace('{days}', String(days))}</p>
{/if}

<style>
  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-2);
  }
  .filters input {
    flex: 1 1 12rem;
    min-width: 0;
  }
  ul {
    margin: 0;
    padding: 0;
    list-style: none;
  }
  li {
    padding: var(--space-2) 0;
    overflow-wrap: anywhere;
  }
  li + li {
    border-top: 1px solid var(--line);
  }
  .what {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--space-2);
  }
  .muted {
    font-size: var(--text-sm);
  }
  .outcome,
  .error {
    color: var(--danger);
  }
</style>
