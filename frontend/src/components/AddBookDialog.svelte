<script lang="ts">
  import { onDestroy } from 'svelte';
  import { dropped, hasFiles, type Dropped } from '../lib/drop';
  import { t } from '../lib/i18n';
  import { notices } from '../lib/notices.svelte';
  import { FORMATS, Upload } from '../lib/upload.svelte';
  import Modal from './Modal.svelte';
  import UploadResults from './UploadResults.svelte';

  let {
    libraryId,
    onClose,
    onUploaded,
  }: { libraryId: string; onClose: () => void; onUploaded: () => void } = $props();

  // Made when there is something to send: it can last longer than the dialog.
  let upload = $state.raw<Upload>();
  onDestroy(() => {
    if (upload?.busy) notices.add({ text: $t('add_book'), error: false, upload });
  });
  let dragOver = $state(false);
  let fileInput = $state<HTMLInputElement>();

  async function send(what: Dropped): Promise<void> {
    if (upload?.busy) return;
    upload ??= new Upload();
    if (await upload.send(libraryId, what)) onUploaded();
  }

  function onInputChange(e: Event): void {
    const input = e.currentTarget as HTMLInputElement;
    void send({ files: Array.from(input.files ?? []), folders: [] });
    input.value = '';
  }

  function onDrop(e: DragEvent): void {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dragOver = false;
    void send(dropped(e.dataTransfer));
  }

  function onDragOver(e: DragEvent): void {
    if (!hasFiles(e)) return;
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
      accept={FORMATS.map((format) => `.${format}`).join()}
      onchange={onInputChange}
    />

    {#if upload?.items.length}<UploadResults items={upload.items} />{/if}

    <div class="actions">
      <button type="button" class="primary" onclick={onClose} disabled={upload?.busy}>
        {$t('close')}
      </button>
    </div>
  </div>
</Modal>

<style>
  .add {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }
  .dropzone {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: var(--space-2);
    padding: var(--space-5) var(--space-4);
    border: 2px dashed var(--line);
    border-radius: var(--radius);
    background: var(--surface-2);
    text-align: center;
    cursor: pointer;
    transition:
      border-color 0.15s,
      background 0.15s;
  }
  .dropzone.over {
    border-color: var(--accent);
    background: color-mix(in srgb, var(--accent) 8%, transparent);
  }
  .dz-main {
    margin: 0;
    font-weight: var(--weight-bold);
  }
  .dz-or {
    margin: 0;
    color: var(--muted);
    font-size: var(--text-sm);
  }
  .dz-formats {
    margin: var(--space-1) 0 0;
    color: var(--muted);
    font-size: var(--text-xs);
  }
  .hidden-input {
    display: none;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: var(--space-2);
    margin-top: var(--space-1);
  }
</style>
