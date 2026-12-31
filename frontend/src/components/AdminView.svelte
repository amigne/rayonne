<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { addressOf, sections, tabOf, type Tab } from '../lib/admin';
  import { api, type User } from '../lib/api';
  import { t } from '../lib/i18n';
  import { unsaved } from '../lib/unsaved.svelte';
  import AbsentSettings from './AbsentSettings.svelte';
  import AccountList from './AccountList.svelte';
  import AiSettings from './AiSettings.svelte';
  import AssistantSettings from './AssistantSettings.svelte';
  import AuditLog from './AuditLog.svelte';
  import InvitationForm from './InvitationForm.svelte';
  import MailSettings from './MailSettings.svelte';
  import RegistrationSettings from './RegistrationSettings.svelte';
  import ShopSettings from './ShopSettings.svelte';
  import ModuleSettings from './ModuleSettings.svelte';
  import SourceSettings from './SourceSettings.svelte';
  import VoyageSettings from './VoyageSettings.svelte';

  let { user, onBack }: { user: User; onBack: () => void } = $props();

  const tabs = sections.flatMap((section): readonly Tab[] => section.tabs);
  let chosen = $state<Tab>();
  const tab = $derived(chosen ?? tabOf(window.location.hash));

  // In the address, to be found again when the page is loaded again.
  function write(address: string): void {
    const { pathname, search } = window.location;
    window.history.replaceState({}, '', pathname + search + address);
  }
  $effect(() => write(addressOf(tab)));
  onMount(() => () => write(''));

  let recoverable = $state(true);
  onMount(() => {
    // Only a warning: the tabs tell what does not work.
    api
      .adminGetRegistration()
      .then((settings) => (recoverable = settings.recovery_key_set !== false))
      .catch(() => {});
  });

  /** The top bar stays above the page: the tabs stop below it. */
  let above = $state(0);
  let list = $state<HTMLElement>();
  function measure(): void {
    above = document.querySelector<HTMLElement>('.appbar')?.offsetHeight ?? 0;
    // On a small screen, the tabs are on one line that scrolls: shows the current one.
    const button = document.getElementById(`tab-${tab}`);
    if (!list || !button) return;
    const middle = button.offsetLeft + button.offsetWidth / 2;
    list.scrollLeft = middle - list.clientWidth / 2;
  }
  $effect(measure);

  async function show(to: Tab): Promise<void> {
    if (to === tab) return;
    unsaved.leave(async () => {
      chosen = to;
      await tick();
      // Not in the middle of the new content.
      const top = list?.parentElement?.getBoundingClientRect().top ?? 0;
      if (top < 0) window.scrollBy({ top: top - above, behavior: 'instant' });
    });
  }

  /** The arrows go from one tab to the next, Enter shows it. */
  function onKey(e: KeyboardEvent): void {
    const at = tabs.findIndex((name) => `tab-${name}` === (e.target as HTMLElement).id);
    const places: Record<string, number> = {
      ArrowDown: at + 1,
      ArrowRight: at + 1,
      ArrowUp: at - 1,
      ArrowLeft: at - 1,
      Home: 0,
      End: tabs.length - 1,
    };
    if (at < 0 || !(e.key in places) || e.altKey || e.ctrlKey || e.metaKey) return;
    e.preventDefault();
    const next = tabs[(places[e.key] + tabs.length) % tabs.length];
    document.getElementById(`tab-${next}`)?.focus();
  }
</script>

<svelte:window onresize={measure} />

<section class="admin" style:--above="{above}px">
  <div class="head">
    <button onclick={onBack}>← {$t('back')}</button>
    <h2>{$t('admin')}</h2>
  </div>

  {#if !recoverable}<p class="warning" role="note">{$t('no_recovery_key')}</p>{/if}

  <div class="panes">
    <div class="tabs" bind:this={list}>
      {#each sections as section (section.name)}
        <div class="group">
          <h3 id={section.name}>{$t(section.name)}</h3>
          <div
            role="tablist"
            aria-orientation="vertical"
            aria-labelledby={section.name}
            tabindex="-1"
            onkeydown={onKey}
          >
            {#each section.tabs as name (name)}
              <button
                role="tab"
                id="tab-{name}"
                aria-selected={name === tab}
                aria-controls="admin-panel"
                tabindex={name === tab ? 0 : -1}
                onclick={() => show(name)}
              >
                {$t(`tab_${name}`)}
              </button>
            {/each}
          </div>
        </div>
      {/each}
    </div>

    <div class="panel" role="tabpanel" id="admin-panel" aria-labelledby="tab-{tab}">
      {#if tab === 'accounts'}
        <AccountList {user} />
      {:else if tab === 'invitations'}
        <InvitationForm />
      {:else if tab === 'registration'}
        <RegistrationSettings />
      {:else if tab === 'sources'}
        <SourceSettings />
        <ModuleSettings />
      {:else if tab === 'shops'}
        <ShopSettings />
      {:else if tab === 'absent'}
        <AbsentSettings />
      {:else if tab === 'ai'}
        <AiSettings />
        <VoyageSettings />
      {:else if tab === 'assistants'}
        <AssistantSettings />
      {:else if tab === 'email'}
        <MailSettings />
      {:else}
        <h3>{$t('audit')}</h3>
        <AuditLog />
      {/if}
    </div>
  </div>
</section>

<style>
  .head {
    display: flex;
    align-items: center;
    gap: var(--space-3);
    margin-bottom: var(--space-4);
  }
  .head h2 {
    margin: 0;
  }
  .warning {
    margin: 0 0 var(--space-4);
    padding: var(--space-3) var(--space-4);
    background: var(--surface);
    border: 1px solid var(--line);
    border-left: 3px solid var(--warning);
    border-radius: var(--radius);
  }
  .panes {
    display: grid;
    grid-template-columns: 14rem minmax(0, 1fr);
    background: var(--surface);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    box-shadow: var(--shadow-sm);
  }
  .tabs {
    position: sticky;
    top: var(--above);
    align-self: start;
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
    max-height: calc(100vh - var(--above) - var(--footer-h));
    padding: var(--space-4) var(--space-3);
    overflow-y: auto;
  }
  .tabs h3 {
    margin: 0;
    padding: 0 var(--space-3) var(--space-1);
    color: var(--muted);
    font-size: var(--text-xs);
    letter-spacing: 0.05em;
    text-transform: uppercase;
  }
  [role='tablist'] {
    display: flex;
    flex-direction: column;
    gap: var(--space-0);
  }
  [role='tab'] {
    padding: var(--space-2) var(--space-3);
    background: none;
    border-color: transparent;
    color: var(--ink);
    text-align: left;
  }
  [role='tab']:hover {
    background: var(--surface-2);
  }
  [role='tab'][aria-selected='true'] {
    background: var(--accent-weak);
    color: var(--accent);
    font-weight: var(--weight-medium);
    box-shadow: inset 3px 0 var(--accent);
  }
  .panel {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    min-width: 0;
    min-height: 24rem;
    padding: var(--space-5);
    border-left: 1px solid var(--line);
  }
  .panel > :global(h3) {
    margin: 0;
  }
  .panel > :global(form + h3) {
    margin-top: var(--space-5);
  }

  @media (max-width: 760px) {
    .panes {
      grid-template-columns: minmax(0, 1fr);
    }
    .tabs {
      z-index: 2;
      flex-direction: row;
      padding: var(--space-2) var(--space-3);
      background: var(--surface);
      border-bottom: 1px solid var(--line);
      border-radius: var(--radius) var(--radius) 0 0;
      overflow: auto hidden;
    }
    .tabs h3 {
      white-space: nowrap;
    }
    [role='tablist'] {
      flex-direction: row;
    }
    [role='tab'] {
      white-space: nowrap;
    }
    [role='tab'][aria-selected='true'] {
      box-shadow: inset 0 -3px var(--accent);
    }
    .panel {
      padding: var(--space-4);
      border-left: none;
    }
  }
</style>
