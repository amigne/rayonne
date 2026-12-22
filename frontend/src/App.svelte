<script lang="ts">
  import { t, locale, setLocale } from './lib/i18n';

  let health = $state<string>('…');

  async function checkHealth(): Promise<void> {
    try {
      const res = await fetch('/api/health');
      const data = await res.json();
      health = `${data.status} (db: ${data.database})`;
    } catch {
      health = 'injoignable';
    }
  }

  $effect(() => {
    checkHealth();
  });
</script>

<main>
  <header>
    <h1>Rayonne</h1>
    <nav>
      <button class={$locale === 'fr' ? 'active' : ''} onclick={() => setLocale('fr')}>FR</button>
      <button class={$locale === 'en' ? 'active' : ''} onclick={() => setLocale('en')}>EN</button>
    </nav>
  </header>

  <p class="tagline">{$t('tagline')}</p>
  <p class="status">{$t('backend')} : <strong>{health}</strong></p>
</main>
