<script lang="ts">
  import { t } from '../lib/i18n';
  import { nextTheme, setTheme, theme } from '../lib/theme';

  const next = $derived(nextTheme($theme));
  const label = $derived(
    `${$t('theme')}${$t('colon')} ${$t(`theme_${$theme}`)}. ${$t('theme_next')}${$t('colon')} ${$t(`theme_${next}`)}`,
  );
</script>

<button class="theme-toggle" onclick={() => setTheme(next)} title={label} aria-label={label}>
  <svg viewBox="0 0 24 24" aria-hidden="true">
    {#if $theme === 'light'}
      <circle cx="12" cy="12" r="4" />
      <path
        d="M12 2v2.5M12 19.5V22M2 12h2.5M19.5 12H22M4.9 4.9l1.8 1.8M17.3 17.3l1.8 1.8M4.9 19.1l1.8-1.8M17.3 6.7l1.8-1.8"
      />
    {:else if $theme === 'dark'}
      <path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5z" />
    {:else}
      <!-- Half light, half dark: follows the device. -->
      <circle cx="12" cy="12" r="8.5" />
      <path class="half" d="M12 3.5a8.5 8.5 0 0 1 0 17z" />
    {/if}
  </svg>
</button>

<style>
  .theme-toggle {
    display: grid;
    place-items: center;
    width: 2.4rem;
    height: 2.4rem;
    padding: 0;
    border-radius: var(--radius-pill);
  }
  svg {
    width: 1.25rem;
    height: 1.25rem;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.8;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
  .half {
    fill: currentColor;
  }
</style>
