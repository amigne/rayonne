<script lang="ts">
  import { t } from '../lib/i18n';

  // Version : source de vérité unique injectée au build (cf. vite.config.ts).
  const version = import.meta.env.VITE_APP_VERSION;
  // Année de copyright dynamique.
  const year = new Date().getFullYear();
</script>

<footer class="footer" aria-label={$t('footer_label')}>
  <span class="footer__brand">Rayonne</span>
  <span class="footer__sep" aria-hidden="true">·</span>
  <span class="footer__version">{$t('version')}&nbsp;{version}</span>
  <span class="footer__sep" aria-hidden="true">·</span>
  <span class="footer__copy">
    © {year} Rayonne ·
    <a href="https://github.com/amigne/rayonne" target="_blank" rel="noreferrer">
      {$t('free_software')}
    </a>
  </span>
</footer>
