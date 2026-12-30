/** Files dragged from outside the page. */

// Browsers also announce files when an image of a page is dragged.
let fromPage = false;
/** To call once the page had its say: a drag that it cancelled never takes place, and no
 * `dragend` would follow. */
export const dragStarted = (e: Event): void => void (fromPage = !e.defaultPrevented);
/** Also to call when the pointer moves or is pressed, which browsers do not tell during a
 * drag: the `dragend` of what left the page meanwhile never comes. */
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

const FORMAT_OF_TYPE: Record<string, string> = {
  'application/epub+zip': 'EPUB',
  'application/pdf': 'PDF',
  'application/vnd.comicbook+zip': 'CBZ',
  'application/x-cbz': 'CBZ',
  'application/vnd.comicbook-rar': 'CBR',
  'application/x-cbr': 'CBR',
  'application/vnd.amazon.mobi8-ebook': 'AZW3',
  'application/x-mobipocket-ebook': 'MOBI',
};

/** The format of the file being dragged. Its name is only known once it is dropped, and
 * not every system tells its type. Nothing with several files. */
export function draggedFormat(e: DragEvent): string | undefined {
  const items = Array.from(e.dataTransfer?.items ?? []);
  return items.length === 1 ? FORMAT_OF_TYPE[items[0].type] : undefined;
}
