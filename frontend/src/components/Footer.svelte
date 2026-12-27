<script lang="ts">
  import { t } from '../lib/i18n';

  // Written by the build, see vite.config.ts.
  const version = import.meta.env.VITE_APP_VERSION;
  // Year of the copyright.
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
  <span class="footer__sep" aria-hidden="true">·</span>
  <!-- Made by the build, see notices.ts. -->
  <a class="footer__notices" href="/notices.txt" target="_blank" rel="noreferrer">
    {$t('notices')}
  </a>
</footer>
