// How much of a file is sent.
import { render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import AddFormats from '../src/components/AddFormats.svelte';
import UploadResults from '../src/components/UploadResults.svelte';
import { api, ApiError, getToken, setToken, type BookRecord } from '../src/lib/api';
import { Upload } from '../src/lib/upload.svelte';

/** Stands in for the browser, and sends when the test says so. */
class Call {
  static last: Call;
  upload: { onprogress?: (e: object) => void; onload?: () => void } = {};
  onload?: () => void;
  onerror?: () => void;
  headers: Record<string, string> = {};
  status = 0;
  statusText = '';
  responseText = '';
  constructor() {
    Call.last = this;
  }
  open = vi.fn();
  send = vi.fn();
  setRequestHeader(name: string, value: string) {
    this.headers[name] = value;
  }
  getResponseHeader = () => 'application/json';
  async sent(loaded: number, total: number) {
    this.upload.onprogress!({ lengthComputable: total > 0, loaded, total });
    await tick();
  }
  async answer(status: number, body: object) {
    this.status = status;
    this.responseText = JSON.stringify(body);
    this.onload!();
  }
}

const file = new File(['content'], 'A.epub');
const calls = () => vi.waitFor(() => expect(Call.last?.send).toHaveBeenCalled());

beforeEach(() => {
  Call.last = undefined as never;
  vi.stubGlobal('XMLHttpRequest', Call);
});
afterEach(() => {
  vi.unstubAllGlobals();
  setToken(null);
});

describe('a file that is sent', () => {
  it('fills its line, then waits for the server', async () => {
    const upload = new Upload();
    const done = upload.send('l1', { files: [file, new File(['b'], 'B.epub')], folders: [] });
    await calls();
    const first = Call.last;
    render(UploadResults, { items: upload.items });
    const bar = () => screen.getByRole('progressbar', { name: 'A.epub' });

    // The size is not known yet, or never.
    await first.sent(10, 0);
    expect(screen.getByText('Envoi…')).toBeTruthy();
    expect(bar().hasAttribute('aria-valuenow')).toBe(false);

    await first.sent(459, 1000);
    expect(screen.getByText('Envoi… 45 %')).toBeTruthy();
    expect(bar().getAttribute('aria-valuenow')).toBe('45');
    expect(bar().style.width).toBe('45%');
    // The other one waits.
    expect(screen.getAllByRole('progressbar')).toHaveLength(1);

    await first.sent(1000, 1000);
    expect(screen.queryByText(/Envoi/)).toBeNull();
    expect(screen.getByText('Traitement…')).toBeTruthy();
    expect(bar().style.width).toBe('100%');

    await first.answer(200, { status: 'imported', title: 'A' });
    await vi.waitFor(() => expect(Call.last).not.toBe(first));
    expect(screen.queryByRole('progressbar', { name: 'A.epub' })).toBeNull();
    await Call.last.sent(1, 2);
    Call.last.onerror!();
    expect(await done).toBe(true);
    await tick();
    // What failed does not stay filled, and says the same as before.
    expect(screen.queryByRole('progressbar')).toBeNull();
    expect(screen.getByText(/serveur/)).toBeTruthy();
  });

  it('is refused as any other request', async () => {
    setToken('mine');
    const sent = api.uploadBook('l1', file, () => {});
    expect(Call.last.headers).toEqual({ Authorization: 'Bearer mine' });
    void Call.last.answer(413, { error: 'Too large', code: 'too_large', params: { max: 1 } });
    await expect(sent).rejects.toMatchObject({
      status: 413,
      code: 'too_large',
      params: { max: 1 },
    });
    expect(getToken()).toBe('mine');

    const late = api.uploadBook('l1', file, () => {});
    void Call.last.answer(401, { error: 'Expired' });
    await expect(late).rejects.toBeInstanceOf(ApiError);
    expect(getToken()).toBeNull();
  });

  it('fills the button of the formats of a book', async () => {
    const book = { id: 'a', title: 'A', formats: [] } as unknown as BookRecord;
    const { component } = render(AddFormats, { book, onChanged: () => {} });
    const done = component.add({ files: [file], folders: [] });
    await calls();
    await Call.last.sent(1, 4);
    expect(screen.getByRole('button').textContent).toMatch(/Envoi… 25\s%/);
    expect(screen.getByRole('progressbar').style.width).toBe('25%');
    await Call.last.answer(200, { status: 'added', format: 'EPUB' });
    await done;
    await tick();
    expect(screen.queryByRole('progressbar')).toBeNull();
  });
});
