// What the reader says and keeps, around the pages themselves.
import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi, type MockInstance } from 'vitest';
import Reader from '../src/components/Reader.svelte';
import { api, ApiError } from '../src/lib/api';
import type { EpubEvents } from '../src/lib/epub';
import { messages } from '../src/lib/i18n';
import { notices } from '../src/lib/notices.svelte';
import { unsaved } from '../src/lib/unsaved.svelte';

/** Stands for the pages of an EPUB. */
const pages = vi.hoisted(() => ({
  events: null as unknown,
  place: 'start',
  ends: [] as string[],
  asked: [] as string[],
  drawn: [] as string[][],
  turns: [] as boolean[],
  isRtl: false,
  hasDirection: true,
  asRtl: [] as boolean[],
}));
vi.mock('../src/lib/epub-files', () => ({
  openBook: async () => ({ book: {}, files: { takeError: () => undefined, close() {} } }),
}));
vi.mock('../src/lib/epub', () => ({
  EpubView: class {
    isWhole = false;
    constructor(_book: unknown, _el: unknown, _double: boolean, events: unknown) {
      pages.events = events;
    }
    get place() {
      return pages.place;
    }
    async open() {}
    async start([place]: string[]) {
      return { place };
    }
    async go(place: string) {
      pages.asked.push(place);
      const end = pages.ends.shift() ?? 'shown';
      if (end === 'cut') throw new TypeError('Failed to fetch');
      if (end === 'shown') pages.place = place;
      return end;
    }
    takeSelection() {
      return { cfi: 'passage', excerpt: 'Some words' };
    }
    highlight(cfis: string[]) {
      pages.drawn.push(cfis);
    }
    get isRtl() {
      return pages.isRtl;
    }
    get hasDirection() {
      return pages.hasDirection;
    }
    setRtl(rtl: boolean) {
      pages.asRtl.push(rtl);
    }
    setDouble() {}
    turn(forward: boolean) {
      pages.turns.push(forward);
    }
    close() {}
  },
}));

const down = new ApiError(502, 'bad_gateway', 'Bad gateway');
const events = () => pages.events as EpubEvents;
const button = (name: string | RegExp) => screen.getByRole('button', { name });
const back = () => screen.queryByRole('button', { name: /Reprendre ma lecture/ });
let put: MockInstance<typeof api.putPosition>;

beforeEach(() => {
  Object.assign(pages, { place: 'start', ends: [], asked: [], drawn: [], turns: [], isRtl: false });
  Object.assign(pages, { hasDirection: true, asRtl: [] });
  vi.spyOn(api, 'getPosition').mockResolvedValue({ position: null } as never);
  vi.spyOn(api, 'readerSettings').mockResolvedValue({ settings: null } as never);
  vi.spyOn(api, 'annotations').mockResolvedValue({ annotations: [], shared: [] });
  put = vi.spyOn(api, 'putPosition').mockResolvedValue(undefined);
  vi.stubGlobal('fetch', async () => new Response('file'));
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  notices.clear();
});

async function open() {
  const shown = render(Reader, { bookId: 'a', format: 'EPUB', onBack: vi.fn() });
  await waitFor(() => expect(button(/Suivant/)).toHaveProperty('disabled', false));
  return shown;
}

describe('the place in a book', () => {
  it('is said not to be saved, then sent again', async () => {
    await open();
    await waitFor(() => expect(put).toHaveBeenCalledOnce(), { timeout: 2000 });
    put.mockRejectedValueOnce(down);
    events().moved('second', true);
    await screen.findByText(/Votre place dans le document n’est pas enregistrée/, undefined, {
      timeout: 2000,
    });
    await userEvent.click(button('Réessayer'));
    await waitFor(() => expect(screen.queryByText(/n’est pas enregistrée/)).toBeNull());
    expect(put).toHaveBeenLastCalledWith('a', 'EPUB', { cfi: 'second' }, true);
  });

  it('is said not to be saved once the reader is closed', async () => {
    const { unmount } = await open();
    put.mockRejectedValue(down);
    events().moved('second', false);
    unmount();
    await waitFor(() => expect(notices.list).toHaveLength(1));
    expect(notices.list[0].text).toContain('Votre place dans le document');
  });

  it('can be found again after a link was followed', async () => {
    await open();
    events().followed('notes.xhtml#n1');
    await waitFor(() => expect(back()).not.toBeNull());
    events().moved('note', false);
    // Another link does not change where to go back to.
    events().followed('notes.xhtml#n2');
    await waitFor(() => expect(pages.asked).toHaveLength(2));
    await userEvent.click(back()!);
    expect(pages.asked.at(-1)).toBe('start');
    await waitFor(() => expect(back()).toBeNull());
    put.mockClear();
    // Without turning a page.
    await waitFor(() => expect(put).toHaveBeenCalledWith('a', 'EPUB', { cfi: 'start' }, false), {
      timeout: 2000,
    });
    expect(put.mock.calls.map(([, , place]) => place)).not.toContainEqual({ cfi: 'note' });
  });

  it('can be found again after a link that was cut, then asked for again', async () => {
    await open();
    pages.ends = ['cut'];
    events().followed('notes.xhtml#n1');
    const again = await screen.findByRole('button', { name: 'Réessayer' });
    expect(back()).toBeNull();
    await userEvent.click(again);
    await waitFor(() => expect(back()).not.toBeNull());
    events().moved('note', false);
    // Going back is cut too.
    pages.ends = ['cut'];
    await userEvent.click(back()!);
    await userEvent.click(await screen.findByRole('button', { name: 'Réessayer' }));
    await waitFor(() => expect(back()).toBeNull());
    expect(pages.asked).toEqual(['notes.xhtml#n1', 'notes.xhtml#n1', 'start', 'start']);
    expect(put.mock.calls.map(([, , place]) => place)).not.toContainEqual({ cfi: 'note' });
  });

  it('stays when a link leads nowhere', async () => {
    await open();
    pages.ends = ['lost'];
    events().followed('gone.xhtml');
    await screen.findByText(/Ce passage n’est plus dans le fichier/);
    expect(back()).toBeNull();
    events().followed(null);
    expect(pages.asked).toEqual(['gone.xhtml']);
    // Pages that are turned are saved.
    events().moved('second', false);
    await waitFor(
      () => expect(put).toHaveBeenLastCalledWith('a', 'EPUB', { cfi: 'second' }, false),
      { timeout: 2000 },
    );
  });
});

it('a passage that was refused can be sent again without selecting it', async () => {
  const create = vi.spyOn(api, 'createAnnotation').mockRejectedValueOnce(down);
  await open();
  events().selected(true);
  await waitFor(() => expect(button(/Surligner/)).toHaveProperty('disabled', false));
  await userEvent.click(button(/Surligner/));
  await screen.findByText(/Ce passage n’est pas surligné/);
  create.mockResolvedValue({ id: 'n' });
  await userEvent.click(button('Réessayer'));
  await screen.findByRole('button', { name: /Annotations.*\(1\)/ });
  expect(screen.queryByText(/n’est pas surligné/)).toBeNull();
  expect(create).toHaveBeenLastCalledWith(
    'a',
    expect.objectContaining({ location: { cfi: 'passage' }, excerpt: 'Some words' }),
  );
  expect(pages.drawn.at(-1)).toEqual(['passage']);
});

it('the button of annotations tells whether they are shown', async () => {
  await open();
  const list = button(/Annotations/);
  expect(list.getAttribute('aria-expanded')).toBe('false');
  await userEvent.click(list);
  expect(list.getAttribute('aria-expanded')).toBe('true');
});

function openComic(count: number, decode: () => Promise<void>) {
  vi.spyOn(api, 'comicPages').mockResolvedValue({ pages: count } as never);
  Object.assign(URL, { createObjectURL: () => 'blob:', revokeObjectURL() {} });
  HTMLImageElement.prototype.decode = decode;
  render(Reader, { bookId: 'a', format: 'CBZ', onBack: vi.fn() });
}
const damaged = () => Promise.reject(new Error('damaged'));

describe('a comic whose pages are all on screen', () => {
  const read = async (count: number, decode: () => Promise<void>) => {
    openComic(count, decode);
    await waitFor(() => expect(put).toHaveBeenCalled(), { timeout: 2000 });
    return put.mock.calls.at(-1)![3];
  };
  it('is read', async () => expect(await read(1, async () => {})).toBe(true));
  it('is not read when there are more', async () =>
    expect(await read(3, async () => {})).toBe(false));
  it('is not read when its page did not come', async () =>
    expect(await read(1, damaged)).toBe(false));
});

it('a note being typed holds the page, and is saved when the book is closed', async () => {
  const user = userEvent.setup();
  const location = { cfi: 'passage' };
  const one = { id: 'n', format: 'EPUB', location, excerpt: 'Words', color: 'blue' };
  const annotations = [{ ...one, note: null, shared: false }];
  vi.spyOn(api, 'annotations').mockResolvedValue({ annotations, shared: [] } as never);
  const update = vi.spyOn(api, 'updateAnnotation').mockResolvedValue(undefined as never);
  const { unmount } = await open();
  await user.click(button(/Annotations/));
  const note = await screen.findByLabelText(messages.fr.note_ph);
  expect(unsaved.onPage).toBe(false);
  await user.type(note, 'First');
  expect(unsaved.onPage).toBe(true);
  await user.tab();
  await waitFor(() => expect(unsaved.onPage).toBe(false));
  expect(update).toHaveBeenLastCalledWith('n', { note: 'First', color: 'blue' });
  await user.type(note, ' more');
  unmount();
  expect(update).toHaveBeenLastCalledWith('n', { note: 'First more', color: 'blue' });
  expect(update).toHaveBeenCalledTimes(2);
});

it('a book for Kindle opens once the server has prepared it', async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  let asked = 0;
  vi.stubGlobal('fetch', async () => {
    asked++;
    if (asked > 2) return new Response('file');
    const refusal = { code: 'reading_waiting', error: 'wait' };
    return new Response(JSON.stringify(refusal), { status: 400 });
  });
  render(Reader, { bookId: 'a', format: 'AZW3', onBack: vi.fn() });
  await screen.findAllByText('Préparation du document pour la lecture…');
  await vi.advanceTimersByTimeAsync(4500);
  await waitFor(() => expect(button(/Suivant/)).toHaveProperty('disabled', false));
  expect(asked).toBe(3);
  expect(screen.queryByRole('alert')).toBeNull();
  vi.useRealTimers();
});

it('a protected book says why it cannot be read', async () => {
  const refusal = { code: 'file_protected', error: 'no' };
  vi.stubGlobal('fetch', async () => new Response(JSON.stringify(refusal), { status: 400 }));
  render(Reader, { bookId: 'a', format: 'AZW3', onBack: vi.fn() });
  await screen.findByText(/^Ce fichier est protégé par son vendeur/);
});

describe('a comic', () => {
  it('is not read when its last page did not come', async () => {
    const user = userEvent.setup();
    let left = 1;
    openComic(2, () => (left-- > 0 ? Promise.resolve() : damaged()));
    await screen.findByRole('img');
    await user.click(button(/Suivant/));
    await screen.findByText(messages.fr.page_unreadable);
    await waitFor(() => expect(put).toHaveBeenLastCalledWith('a', 'CBZ', { page: 1 }, false), {
      timeout: 2000,
    });
    left = 1;
    await user.click(button('Réessayer'));
    await waitFor(() => expect(put).toHaveBeenLastCalledWith('a', 'CBZ', { page: 1 }, true), {
      timeout: 2000,
    });
  });

  it('can have a bookmark before its page is there', async () => {
    vi.mocked(api.getPosition).mockResolvedValue({ position: { page: 3 } } as never);
    const create = vi.spyOn(api, 'createAnnotation').mockResolvedValue({ id: 'n' });
    openComic(9, () => new Promise(() => {}));
    await userEvent.click(await screen.findByRole('button', { name: /Marquer/ }));
    expect(create).toHaveBeenCalledWith('a', expect.objectContaining({ location: { page: 3 } }));
  });

  it('is no longer said to be loading once its first page failed', async () => {
    openComic(1, damaged);
    await screen.findByRole('alert');
    expect(screen.getByRole('status').textContent).toBe('');
  });

  it('keeps its direction when its settings could not be read at first', async () => {
    const user = userEvent.setup();
    const save = vi.spyOn(api, 'saveReaderSettings').mockResolvedValue({});
    const settings = { double_page: false, rtl: true };
    vi.mocked(api.readerSettings).mockRejectedValueOnce(down).mockRejectedValueOnce(down);
    vi.mocked(api.readerSettings).mockResolvedValue({ settings, type: 'comic' });
    openComic(3, async () => {});
    await user.click(await screen.findByRole('button', { name: /Double page/ }));
    expect(save).not.toHaveBeenCalled();
    await user.click(button(/Double page/));
    await user.click(button(/Double page/));
    await waitFor(() => expect(save).toHaveBeenCalled());
    expect(save.mock.calls.every(([, sent]) => sent.rtl)).toBe(true);
    button(messages.fr.reading_rtl);
  });
});

it.each([true, false])('the arrows follow the direction of the book (%s)', async (isRtl) => {
  pages.isRtl = isRtl;
  await open();
  await userEvent.keyboard('{ArrowLeft}{ArrowRight}');
  expect(pages.turns).toEqual([isRtl, !isRtl]);
});

it('a book can be asked for again when the server asks to wait', async () => {
  vi.mocked(api.getPosition).mockRejectedValueOnce(new ApiError(429, 'wait', 'too_many_requests'));
  render(Reader, { bookId: 'a', format: 'EPUB', onBack: vi.fn() });
  await userEvent.click(await screen.findByRole('button', { name: 'Réessayer' }));
  await waitFor(() => expect(button(/Suivant/)).toHaveProperty('disabled', false));
});

describe('passages that could not be highlighted', () => {
  const fail = async () => {
    const create = vi.spyOn(api, 'createAnnotation').mockRejectedValue(down);
    const { unmount } = await open();
    events().selected(true);
    await waitFor(() => expect(button(/Surligner/)).toHaveProperty('disabled', false));
    await userEvent.click(button(/Surligner/));
    await screen.findByText(/Ce passage n’est pas surligné/);
    expect(unsaved.onPage).toBe(true);
    return { create, unmount };
  };
  it('are sent once more when the book is closed', async () => {
    const { create, unmount } = await fail();
    create.mockResolvedValue({ id: 'n' });
    unmount();
    await waitFor(() => expect(create).toHaveBeenCalledTimes(2));
    expect(notices.list.filter(({ text }) => text.includes('surligné'))).toEqual([]);
  });
  it('are told when they still cannot be', async () => {
    const { unmount } = await fail();
    unmount();
    await waitFor(() =>
      expect(notices.list.at(-1)?.text).toMatch(/n’est pas surligné.*Some words/),
    );
  });
});

it('sharing a passage leaves its note as it is on the server', async () => {
  const one = { id: 'n', format: 'EPUB', location: { cfi: 'p' }, excerpt: 'Words', color: 'blue' };
  const annotations = [{ ...one, note: 'Loaded', shared: false }];
  vi.mocked(api.annotations).mockResolvedValue({ annotations, shared: [] } as never);
  const update = vi.spyOn(api, 'updateAnnotation').mockResolvedValue({});
  await open();
  await userEvent.click(button(/Annotations/));
  await userEvent.click(screen.getByRole('checkbox'));
  expect(update).toHaveBeenCalledExactlyOnceWith('n', { shared: true });
});

describe('a manga', () => {
  const settle = (rtl: boolean | null, type = 'manga') =>
    vi
      .mocked(api.readerSettings)
      .mockResolvedValue({ settings: { double_page: false, rtl }, type } as never);
  const { reading_ltr: toRight, reading_rtl: toLeft } = messages.fr;

  it.each([
    ['manga', null, toLeft],
    ['manga', false, toRight],
    ['comic', null, toRight],
    ['comic', true, toLeft],
  ])(
    'opens in its direction, unless someone chose another one (%s, %s)',
    async (type, rtl, way) => {
      settle(rtl, type);
      openComic(3, async () => {});
      await screen.findByRole('button', { name: way });
    },
  );

  it('keeps its direction when only the double page is chosen', async () => {
    settle(null);
    const save = vi.spyOn(api, 'saveReaderSettings').mockResolvedValue({});
    openComic(3, async () => {});
    await userEvent.click(await screen.findByRole('button', { name: /Double page/ }));
    expect(save).toHaveBeenLastCalledWith('a', { double_page: true, rtl: null });
    await userEvent.click(button(toLeft));
    expect(save).toHaveBeenLastCalledWith('a', { double_page: true, rtl: false });
    button(toRight);
  });

  it('in EPUB follows its file first', async () => {
    settle(null);
    await open();
    expect(screen.queryByRole('button', { name: /Sens de lecture/ })).toBeNull();
  });

  it('in EPUB has the direction of its type when its file has none', async () => {
    settle(null);
    vi.spyOn(api, 'saveReaderSettings').mockResolvedValue({});
    pages.hasDirection = false;
    await open();
    await userEvent.click(button(toLeft));
    expect(pages.asRtl.at(-1)).toBe(false);
  });
});

it('a book has no choice of direction', async () => {
  pages.hasDirection = false;
  vi.mocked(api.readerSettings).mockResolvedValue({ settings: null, type: 'book' });
  await open();
  expect(screen.queryByRole('button', { name: /Sens de lecture/ })).toBeNull();
});
