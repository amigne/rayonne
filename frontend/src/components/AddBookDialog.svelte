<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { explain, t } from '../lib/i18n';
  import Modal from './Modal.svelte';

  let {
    libraryId,
    onClose,
    onUploaded,
  }: { libraryId: string; onClose: () => void; onUploaded: () => void } = $props();

  type ItemState = 'pending' | 'uploading' | 'imported' | 'restored' | 'duplicate' | 'error';
  interface Item {
    name: string;
    state: ItemState;
    title?: string;
    message?: string;
  }

  const ACCEPT = '.epub,.pdf,.cbz,.cbr';

  let items = $state<Item[]>([]);
  let busy = $state(false);
  let dragOver = $state(false);
  let fileInput = $state<HTMLInputElement>();
  let didUpload = false;

  async function handleFiles(files: FileList | File[]): Promise<void> {
    const list = Array.from(files);
    if (list.length === 0 || busy) return;
    busy = true;
    for (const file of list) {
      const item: Item = { name: file.name, state: 'uploading' };
      items = [...items, item];
      const idx = items.length - 1;
      try {
        const r = await api.uploadBook(libraryId, file);
        const next: Item =
          r?.status === 'doublon'
            ? { ...item, state: 'duplicate' }
            : r?.status === 'restauré'
              ? { ...item, state: 'restored', title: r.title }
              : { ...item, state: 'imported', title: r?.title ?? file.name };
        items = items.map((it, i) => (i === idx ? next : it));
        didUpload = true;
      } catch (err) {
        const message =
          err instanceof ApiError && err.status === 413 ? $t('upload_too_large') : $explain(err);
        items = items.map((it, i) => (i === idx ? { ...item, state: 'error', message } : it));
      }
    }
    busy = false;
    if (didUpload) onUploaded();
  }

  function onInputChange(e: Event): void {
    const input = e.currentTarget as HTMLInputElement;
    if (input.files) handleFiles(input.files);
    input.value = '';
  }

  function onDrop(e: DragEvent): void {
    e.preventDefault();
    dragOver = false;
    if (e.dataTransfer?.files?.length) handleFiles(e.dataTransfer.files);
  }

  function onDragOver(e: DragEvent): void {
    e.preventDefault();
    dragOver = true;
  }

  function onDragLeave(): void {
    dragOver = false;
  }
</script>

<Modal title={$t('add_book')} {onClose}>
  <div class="add">
    <div
      class="dropzone {dragOver ? 'over' : ''}"
      role="button"
      tabindex="0"
      aria-label={$t('choose_files')}
      ondrop={onDrop}
      ondragover={onDragOver}
      ondragleave={onDragLeave}
      onclick={() => fileInput?.click()}
      onkeydown={(e) =>
        (e.key === 'Enter' || e.key === ' ') && (e.preventDefault(), fileInput?.click())}
    >
      <p class="dz-main">{$t('drop_zone')}</p>
      <p class="dz-or">{$t('or_pick')}</p>
      <button
        type="button"
        class="primary"
        onclick={(e) => (e.stopPropagation(), fileInput?.click())}
      >
        {$t('choose_files')}
      </button>
      <p class="dz-formats">{$t('supported_formats')}</p>
    </div>

    <input
      bind:this={fileInput}
      class="hidden-input"
      type="file"
      multiple
      accept={ACCEPT}
      onchange={onInputChange}
    />

    {#if items.length}
      <ul class="results">
        {#each items as it (it.name + it.state + (it.title ?? '') + (it.message ?? ''))}
          <li class="row {it.state}">
            <span class="fname">{it.name}</span>
            <span class="status">
              {#if it.state === 'uploading'}{$t('uploading')}
              {:else if it.state === 'imported'}{$t('upload_ok')} · {it.title}
              {:else if it.state === 'restored'}{$t('upload_restored')} · {it.title}
              {:else if it.state === 'duplicate'}{$t('upload_duplicate')}
              {:else if it.state === 'error'}{$t('upload_error')} · {it.message}
              {/if}
            </span>
          </li>
        {/each}
      </ul>
    {/if}

    <div class="actions">
      <button type="button" class="primary" onclick={onClose} disabled={busy}>{$t('close')}</button>
    </div>
  </div>
</Modal>

<style>
  .add {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }
  .dropzone {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 0.5rem;
    padding: 1.5rem 1rem;
    border: 2px dashed var(--line, #ccc);
    border-radius: var(--radius, 0.5rem);
    background: var(--surface-2, var(--surface, #fafafa));
    text-align: center;
    cursor: pointer;
    transition:
      border-color 0.15s,
      background 0.15s;
  }
  .dropzone.over {
    border-color: var(--accent, #3b82f6);
    background: color-mix(in srgb, var(--accent, #3b82f6) 8%, transparent);
  }
  .dz-main {
    margin: 0;
    font-weight: var(--weight-bold, 600);
  }
  .dz-or {
    margin: 0;
    color: var(--muted, #666);
    font-size: 0.85rem;
  }
  .dz-formats {
    margin: 0.25rem 0 0;
    color: var(--muted, #666);
    font-size: 0.78rem;
  }
  .hidden-input {
    display: none;
  }
  .results {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    max-height: 14rem;
    overflow: auto;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 0 0.75rem;
    padding: 0.35rem 0.5rem;
    border-radius: var(--radius-sm, 0.35rem);
    background: var(--surface-2, var(--surface, #f5f5f5));
    font-size: 0.85rem;
  }
  .fname {
    max-width: 100%;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .status {
    overflow-wrap: anywhere;
    color: var(--muted, #666);
  }
  .row.imported .status {
    color: var(--success, #2e7d32);
  }
  .row.duplicate .status {
    color: var(--warning, #b7791f);
  }
  .row.error .status {
    color: var(--danger, #c0392b);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 0.5rem;
    margin-top: 0.25rem;
  }
</style>
