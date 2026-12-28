<script lang="ts">
  import { t } from '../lib/i18n';
</script>

<span class="check">{$t('to_check')}</span>

<style>
  .check {
    padding: 0 var(--space-2);
    border: 1px solid var(--accent);
    border-radius: var(--radius-pill);
    background: var(--accent-weak);
    color: var(--accent);
    font-size: var(--text-xs);
    font-weight: var(--weight-medium);
    white-space: nowrap;
  }
</style>
