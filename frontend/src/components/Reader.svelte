<script lang="ts">
  import { api, authBlob } from '../lib/api';
  import { t } from '../lib/i18n';
  import { theme } from '../lib/theme';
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
  let annotations = $state<any[]>([]);
  let showPanel = $state(false);

  let rendition: any = null;
  let epubBook: any = null;
  let objectUrls: string[] = [];
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  let unsubTheme: (() => void) | undefined;

  const HIGHLIGHT_FILL = '#ffd54a';

  /**
   * Applique le thème actif au contenu EPUB (rendu dans une iframe isolée qui
   * ne voit pas nos variables CSS). Les couleurs sont lues sur les design
   * tokens via getComputedStyle, pour garder app.css comme source de vérité.
   */
  function applyEpubTheme(): void {
    if (!rendition?.themes) return;
    const cs = getComputedStyle(document.documentElement);
    const ink = cs.getPropertyValue('--ink').trim() || '#26201a';
    const bg = cs.getPropertyValue('--surface').trim() || '#ffffff';
    const accent = cs.getPropertyValue('--accent').trim() || '#8d5a3b';
    try {
      rendition.themes.register('rayonne', {
        body: { color: `${ink} !important`, background: `${bg} !important` },
        a: { color: `${accent} !important` },
      });
      rendition.themes.select('rayonne');
    } catch {
      /* rendu non prêt */
    }
  }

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

  async function loadAnnotations(fmt: string): Promise<void> {
    try {
      const r = await api.annotations(bookId, fmt);
      annotations = r.annotations ?? [];
    } catch {
      annotations = [];
    }
  }

  function applyHighlight(cfi: string): void {
    try {
      rendition?.annotations?.add(
        'highlight',
        cfi,
        {},
        undefined,
        'rayonne-hl',
        { fill: HIGHLIGHT_FILL, 'fill-opacity': '0.35' },
      );
    } catch {
      /* ancre invalide pour ce rendu */
    }
  }

  async function openEpub(buf: ArrayBuffer, saved: any): Promise<void> {
    epubBook = ePub(buf);
    const el = await waitContainer();
    rendition = epubBook.renderTo(el, { width: '100%', height: '100%', spread: 'auto' });
    applyEpubTheme();
    // Réappliquer le thème EPUB quand l'utilisateur change de thème.
    unsubTheme = theme.subscribe(() => applyEpubTheme());
    await rendition.display(saved?.cfi ?? undefined);
    rendition.on('relocated', (loc: any) => {
      const cfi = loc?.start?.cfi;
      if (cfi) savePos({ cfi });
    });
    // Surlignage par sélection de texte.
    rendition.on('selected', (cfiRange: string, contents: any) => {
      const text = contents?.window?.getSelection()?.toString()?.trim() ?? '';
      void addHighlight(cfiRange, text);
      try {
        contents.window.getSelection().removeAllRanges();
      } catch {
        /* ignore */
      }
    });
    // Réafficher les surlignages existants à chaque rendu de section.
    rendition.on('rendered', () => {
      applyEpubTheme();
      for (const a of annotations) {
        if (a.location?.cfi) applyHighlight(a.location.cfi);
      }
    });
    for (const a of annotations) {
      if (a.location?.cfi) applyHighlight(a.location.cfi);
    }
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

  async function addHighlight(cfi: string, excerpt: string): Promise<void> {
    try {
      const r = await api.createAnnotation(bookId, {
        format: format.toUpperCase(),
        location: { cfi },
        excerpt,
        color: 'yellow',
      });
      annotations = [
        ...annotations,
        { id: r.id, format: format.toUpperCase(), location: { cfi }, excerpt, note: null, color: 'yellow' },
      ];
      applyHighlight(cfi);
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  async function bookmarkPage(): Promise<void> {
    try {
      const r = await api.createAnnotation(bookId, {
        format: format.toUpperCase(),
        location: { page },
        color: 'blue',
      });
      annotations = [
        ...annotations,
        { id: r.id, format: format.toUpperCase(), location: { page }, excerpt: null, note: null, color: 'blue' },
      ];
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  function goTo(a: any): void {
    if (kind === 'epub' && a.location?.cfi) {
      rendition?.display(a.location.cfi);
    } else if (kind === 'cbz' && typeof a.location?.page === 'number') {
      page = Math.min(a.location.page, Math.max(0, images.length - 1));
      savePos({ page });
    }
  }

  async function removeAnnotation(a: any): Promise<void> {
    try {
      await api.deleteAnnotation(a.id);
      annotations = annotations.filter((x) => x.id !== a.id);
      if (a.location?.cfi) {
        try {
          rendition?.annotations?.remove(a.location.cfi, 'highlight');
        } catch {
          /* ignore */
        }
      }
    } catch (e) {
      error = e instanceof Error ? e.message : 'erreur';
    }
  }

  function saveNote(a: any, note: string): void {
    a.note = note;
    api.updateAnnotation(a.id, { note, color: a.color }).catch(() => {});
  }

  $effect(() => {
    let cancelled = false;
    const fmt = format.toUpperCase();
    kind = fmt === 'EPUB' ? 'epub' : fmt === 'PDF' ? 'pdf' : fmt === 'CBZ' ? 'cbz' : 'other';

    (async () => {
      if (kind === 'other') return;
      try {
        const blob = await authBlob(`/books/${bookId}/formats/${fmt}/read`);
        const saved = await api
          .getPosition(bookId, fmt)
          .then((r) => r.position)
          .catch(() => null);
        if (cancelled) return;
        await loadAnnotations(fmt);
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
      unsubTheme?.();
      unsubTheme = undefined;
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
      <span class="muted hint">{$t('select_to_highlight')}</span>
    {:else if kind === 'cbz' && images.length}
      <button onclick={cbzPrev} disabled={page <= 0}>{$t('prev')}</button>
      <span>{$t('page')} {page + 1} / {images.length}</span>
      <button onclick={cbzNext} disabled={page >= images.length - 1}>{$t('next')}</button>
      <button onclick={bookmarkPage}>★ {$t('bookmark_page')}</button>
    {/if}
    {#if kind === 'epub' || kind === 'cbz'}
      <span class="spacer"></span>
      <button class={showPanel ? 'active' : ''} onclick={() => (showPanel = !showPanel)}>
        {$t('annotations')} ({annotations.length})
      </button>
    {/if}
  </div>

  {#if error}<p class="error">{error}</p>{/if}

  <div class="reader__body">
    <div class="reader__main">
      {#if kind === 'epub'}
        <div class="reader__epub" bind:this={container}></div>
      {:else if kind === 'pdf'}
        {#if pdfUrl}<iframe class="reader__pdf" src={pdfUrl} title="PDF"></iframe>{/if}
      {:else if kind === 'cbz'}
        {#if images.length}<img class="reader__page" src={images[page]} alt={`${$t('page')} ${page + 1}`} />{/if}
      {:else}
        <p class="muted">{$t('cannot_read')}</p>
      {/if}
    </div>

    {#if showPanel && (kind === 'epub' || kind === 'cbz')}
      <aside class="reader__panel">
        <h3>{$t('annotations')}</h3>
        {#if annotations.length === 0}
          <p class="muted">{$t('no_annotations')}</p>
        {:else}
          <ul>
            {#each annotations as a (a.id)}
              <li>
                <button class="anno-go" onclick={() => goTo(a)}>
                  {#if a.excerpt}“{a.excerpt.slice(0, 80)}”{:else if typeof a.location?.page === 'number'}★ {$t('page')} {a.location.page + 1}{:else}↪{/if}
                </button>
                <input
                  class="anno-note"
                  placeholder={$t('note_ph')}
                  value={a.note ?? ''}
                  onchange={(e) => saveNote(a, (e.currentTarget as HTMLInputElement).value)} />
                <button class="ghost" onclick={() => removeAnnotation(a)}>{$t('delete')}</button>
              </li>
            {/each}
          </ul>
        {/if}
      </aside>
    {/if}
  </div>
</section>
