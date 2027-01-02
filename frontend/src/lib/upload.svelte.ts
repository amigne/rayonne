import { api, ApiError } from './api';
import type { Dropped } from './drop';
import { holdDuring } from './unsaved.svelte';

export type ItemState = 'waiting' | 'uploading' | 'imported' | 'restored' | 'duplicate' | 'error';

export interface Item {
  name: string;
  state: ItemState;
  /** The part that is sent, from 0 to 1, once it is known. */
  sent?: number;
  /** Title of the book, once it is there. */
  title?: string;
  error?: unknown;
}

export const FORMATS = ['epub', 'pdf', 'cbz', 'cbr', 'azw3', 'azw', 'mobi', 'prc'];

/** The format that the name of a file tells. */
export const formatOf = (file: File): string => file.name.split('.').pop()!.toLowerCase();

const reject = (code: string): ApiError => new ApiError(400, code, code);

/** Files sent to a library one after the other, and what became of each. */
export class Upload {
  items = $state<Item[]>([]);
  busy = $derived(this.items.some(({ state }) => state === 'waiting' || state === 'uploading'));
  done = $derived(
    this.items.filter(({ state }) => state !== 'waiting' && state !== 'uploading').length,
  );
  failed = $derived(this.items.filter(({ state }) => state === 'error').length);

  /** What was given before is sent first. */
  private before: Promise<unknown> = Promise.resolve();

  /** Tells whether the library may have changed. */
  async send(library: string, { files, folders }: Dropped): Promise<boolean> {
    const first = this.items.length;
    this.items.push(
      ...files.map((file): Item => ({ name: file.name, state: 'waiting' })),
      ...folders.map((name): Item => ({ name, state: 'error', error: reject('folder') })),
    );
    const sent = holdDuring(this.before.then(() => this.sendAll(library, files, first)));
    this.before = sent;
    return sent;
  }

  private async sendAll(library: string, files: File[], first: number): Promise<boolean> {
    let changed = false;
    for (const [i, file] of files.entries()) {
      const item = this.items[first + i];
      // The server checks it too, but only once it has the whole file.
      if (!FORMATS.includes(formatOf(file))) {
        item.state = 'error';
        item.error = reject('unsupported_format');
        continue;
      }
      item.state = 'uploading';
      try {
        const { status, title } = await api.uploadBook(library, file, (sent) => {
          item.sent = sent;
        });
        item.title = title;
        item.state = status === 'duplicate' || status === 'restored' ? status : 'imported';
        changed ||= status !== 'duplicate';
      } catch (error) {
        item.state = 'error';
        item.error = error;
      }
    }
    return changed;
  }
}
