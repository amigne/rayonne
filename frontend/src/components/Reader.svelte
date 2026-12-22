<script lang="ts">
  import { api, authBlob } from '../lib/api';
  import { t } from '../lib/i18n';
  import ePub from 'epubjs';
  import JSZip from 'jszip';

  let { bookId, format, onBack }: { bookId: string; format: string; onBack: () => void } = $props();

  type Kind = 'epub' | 'pdf' | 'cbz' | 'other';

  let container = $state<HTMLDivElement | null>(null);
  let kind = $state<Kind>('other');
  let error = $state('');
  let images = $state<string[]>([]);
  let page = $state(0);
  let pdfUrl = $state('');

  let rendition: any = null;
  let epubBook: any = null;
  let objectUrls: string[] = [];
  let saveTimer: ReturnType<typeof setTimeout> | undefined;

  function savePos(pos: unknown): void {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      api.putPosition(bookId, format.toUpperCase(), pos).catch(() => {});
    }, 800);
  }

  async function waitContainer(): Promise<HTMLElement> {
    for (let i = 0; i < 60; i++) {
      if (container) return container;
      await new Promise((r) => requestAnimationFrame(() => r(null)));
    }
    throw new Error('conteneur indisponible');
  }

  async function openEpub(buf: ArrayBuffer, saved: any): Promise<void> {
    epubBook = ePub(buf);
    const el = await waitContainer();
    rendition = epubBook.renderTo(el, { width: '100%', height: '100%', spread: 'auto' });
    await rendition.display(saved?.cfi ?? undefined);
    rendition.on('relocated', (loc: any) => {
      const cfi = loc?.start?.cfi;
      if (cfi) savePos({ cfi });
    });
  }

  function openPdf(blob: Blob, saved: any): void {
    const url = URL.createObjectURL(blob);
    objectUrls.push(url);
    pdfUrl = url + (saved?.page ? `#page=${saved.page}` : '');
  }

  async function openCbz(buf: ArrayBuffer, saved: any): Promise<void> {
    const zip = await JSZip.loadAsync(buf);
    const names = Object.keys(zip.files)
      .filter((n) => /\.(jpe?g|png|gif|webp)$/i.test(n) && !zip.files[n].dir)
      .sort();
    const urls: string[] = [];
    for (const n of names) {
      const b = await zip.files[n].async('blob');
      const u = URL.createObjectURL(b);
      urls.push(u);
      objectUrls.push(u);
    }
    images = urls;
    page = Math.min(saved?.page ?? 0, Math.max(0, urls.length - 1));
  }

  $effect(() => {
    let cancelled = false;
    const fmt = format.toUpperCase();
    kind = fmt === 'EPUB' ? 'epub' : fmt === 'PDF' ? 'pdf' : fmt === 'CBZ' ? 'cbz' : 'other';

    (async () => {
      if (kind === 'other') return;
      try {
        const blob = await authBlob(`/books/${bookId}/formats/${fmt}`);
        const saved = await api
          .getPosition(bookId, fmt)
          .then((r) => r.position)
          .catch(() => null);
        if (cancelled) return;
        if (kind === 'epub') await openEpub(await blob.arrayBuffer(), saved);
        else if (kind === 'pdf') openPdf(blob, saved);
        else if (kind === 'cbz') await openCbz(await blob.arrayBuffer(), saved);
      } catch (e) {
        if (!cancelled) error = e instanceof Error ? e.message : 'erreur';
      }
    })();

    return () => {
      cancelled = true;
      try {
        rendition?.destroy?.();
        epubBook?.destroy?.();
      } catch {
        /* ignore */
      }
      objectUrls.forEach((u) => URL.revokeObjectURL(u));
      objectUrls = [];
    };
  });

  function cbzPrev(): void {
    if (page > 0) {
      page -= 1;
      savePos({ page });
    }
  }
  function cbzNext(): void {
    if (page < images.length - 1) {
      page += 1;
      savePos({ page });
    }
  }
</script>

<section class="reader">
  <div class="reader__bar">
    <button onclick={onBack}>← {$t('back')}</button>
    {#if kind === 'epub'}
      <button onclick={() => rendition?.prev?.()}>{$t('prev')}</button>
      <button onclick={() => rendition?.next?.()}>{$t('next')}</button>
    {:else if kind === 'cbz' && images.length}
      <button onclick={cbzPrev} disabled={page <= 0}>{$t('prev')}</button>
      <span>{$t('page')} {page + 1} / {images.length}</span>
      <button onclick={cbzNext} disabled={page >= images.length - 1}>{$t('next')}</button>
    {/if}
  </div>

  {#if error}<p class="error">{error}</p>{/if}

  {#if kind === 'epub'}
    <div class="reader__epub" bind:this={container}></div>
  {:else if kind === 'pdf'}
    {#if pdfUrl}<iframe class="reader__pdf" src={pdfUrl} title="PDF"></iframe>{/if}
  {:else if kind === 'cbz'}
    {#if images.length}<img class="reader__page" src={images[page]} alt={`${$t('page')} ${page + 1}`} />{/if}
  {:else}
    <p class="muted">{$t('cannot_read')}</p>
  {/if}
</section>
