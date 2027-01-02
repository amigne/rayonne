<script lang="ts">
  import { sending } from '../lib/i18n';

  // Fills what contains it as a file is sent. The container is positioned and isolated, so
  // that its text stays above.
  let {
    name,
    sent,
  }: {
    /** That of the file. */
    name: string;
    /** From 0 to 1, or nothing if it is not known. */
    sent: number | undefined;
  } = $props();

  const percent = $derived(sent === undefined ? undefined : Math.floor(sent * 100));
</script>

<span
  role="progressbar"
  aria-label={name}
  aria-valuemin="0"
  aria-valuemax="100"
  aria-valuenow={percent}
  aria-valuetext={$sending(sent)}
  style:width="{percent ?? 0}%"
></span>

<style>
  span {
    position: absolute;
    inset: 0 auto 0 0;
    z-index: -1;
    box-sizing: border-box;
    border-bottom: 2px solid var(--accent);
    background: color-mix(in srgb, var(--accent) 22%, transparent);
  }
  @media (prefers-reduced-motion: no-preference) {
    span {
      transition: width 0.2s linear;
    }
  }
</style>
