/** Files dragged from outside the page. */

// Browsers also announce files when an image of a page is dragged.
let fromPage = false;
export const dragStarted = (): void => void (fromPage = true);
export const dragEnded = (): void => void (fromPage = false);

/** Whether files are dragged, rather than text or something of a page. */
export function hasFiles(e: DragEvent): boolean {
  const types = e.dataTransfer?.types ?? [];
  return !fromPage && types.includes('Files') && !types.includes('text/html');
}

/** Files dropped beside a target do nothing. Otherwise the browser would open them. */
export function ignoreDrop(e: DragEvent): void {
  if (e.defaultPrevented || !hasFiles(e)) return;
  if (e.target instanceof HTMLInputElement && e.target.type === 'file') return;
  e.preventDefault();
  if (e.dataTransfer) e.dataTransfer.dropEffect = 'none';
}

export interface Dropped {
  files: File[];
  /** Names of the folders, which cannot be sent. */
  folders: string[];
}

/** What was dropped. To read during the event: it is empty afterwards. */
export function dropped(data: DataTransfer | null): Dropped {
  const files: File[] = [];
  const folders: string[] = [];
  for (const item of data?.items ?? []) {
    if (item.kind !== 'file') continue;
    const entry = item.webkitGetAsEntry?.();
    const file = item.getAsFile();
    if (entry?.isDirectory) folders.push(entry.name);
    else if (file) files.push(file);
  }
  return { files, folders };
}
