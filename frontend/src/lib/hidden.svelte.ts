/**
 * Libraries that people hide from their own screen, until they give their password again. The
 * server keeps them out of all its answers: this only knows of those that it shows now.
 */

import { flushSync } from 'svelte';
import { api, type HiddenState } from './api';
import { inTime } from './wait';

/** The same key on all keyboards, that browsers leave free. */
export const HIDE_KEY = 'F8';

/** The server forgets a page that says nothing for longer than two minutes. */
const BEAT_MS = 30_000;
/** How long a place in a book may take to be saved before its library hides. */
const SAVING_MS = 2000;

/** What a page has on screen: a book, or a library. */
export interface Opened {
  book?: string;
  library?: string;
}

/** Tabs of a browser share the session: they tell each other. */
type Message = 'shown' | 'hide';

/** Without `crypto.randomUUID`, which only works over HTTPS. */
function identifier(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = [...bytes].map((byte) => byte.toString(16).padStart(2, '0')).join('');
  return hex.replace(/^(.{8})(.{4})(.{4})(.{4})(.{12})$/, '$1-$2-$3-$4-$5');
}

const page = identifier();
let state = $state.raw<HiddenState | null>(null);
/** Nothing at all is on screen, until the page is loaded again. */
let covered = $state(false);
let failed = $state(false);
/** Goes up when libraries come, and when some go. */
let came = $state(0);
let went = $state(0);
let opened: Opened = {};
/** What is open here is hidden otherwise. */
let isHere = false;
let timer: ReturnType<typeof setTimeout> | undefined;
let lastAsked = 0;
let saving: Promise<unknown>[] = [];
let channel: BroadcastChannel | undefined;
let onGone: () => void = () => {};

function take(next: HiddenState): void {
  const before = state?.libraries ?? [];
  const [had, has] = [isHere, next.here ?? isHere];
  state = next;
  isHere = has && next.libraries.length > 0;
  plan();
  if (before.some((id) => !next.libraries.includes(id))) {
    // Without news from this page, the server hid what it shows.
    if (had && !isHere && isOpen()) return cover();
    went += 1;
  }
  if (next.libraries.some((id) => !before.includes(id))) came += 1;
}
const isOpen = (): boolean => !!(opened.book || opened.library);

/** Asks again at the end of the delay, and regularly while something is shown. */
function plan(): void {
  clearTimeout(timer);
  if (!state?.libraries.length || covered) return;
  const left = state.seconds_left === null ? Infinity : state.seconds_left * 1000 + 200;
  timer = setTimeout(() => void tell(), Math.min(left, BEAT_MS));
}

/** Tells the server what is open here, and learns what is still shown. */
async function tell(): Promise<void> {
  const number = ++lastAsked;
  try {
    const next = await api.openHidden(page, opened);
    if (number === lastAsked && !covered) take(next);
  } catch {
    // It asks again: a network comes back.
    if (number === lastAsked) plan();
  }
}

/** Takes everything off the screen, at once. */
function cover(): void {
  clearTimeout(timer);
  covered = true;
  flushSync();
  onGone();
}

/** Hides them, whatever is open, then calls what loads the page again. */
async function hide(): Promise<void> {
  if (!covered) {
    covered = true;
    clearTimeout(timer);
    // The components go: the reader sends its place, that the server takes until they hide.
    flushSync();
  }
  failed = false;
  await inTime(Promise.allSettled(saving), SAVING_MS).catch(() => {});
  try {
    await api.hideHidden();
  } catch {
    failed = true;
    return;
  }
  onGone();
}

export const hidden = {
  /** Those that are shown now. */
  get libraries(): string[] {
    return state?.libraries ?? [];
  },
  get minutes(): number {
    return state?.minutes ?? 5;
  },
  get covered(): boolean {
    return covered;
  },
  /** The server did not answer: the page stays empty. */
  get failed(): boolean {
    return failed;
  },
  get came(): number {
    return came;
  },
  get went(): number {
    return went;
  },
  /** Starts, for someone who signed in. `gone` loads the page again, without what it had. */
  async start(gone: () => void): Promise<void> {
    onGone = gone;
    channel ??= globalThis.BroadcastChannel && new BroadcastChannel('rayonne_hidden');
    if (channel) {
      channel.onmessage = ({ data }: MessageEvent<Message>) => {
        if (data === 'hide') void hide();
        else void tell();
      };
    }
    await tell();
  },
  /** What this page has on screen. */
  open(what: Opened): void {
    if (what.book === opened.book && what.library === opened.library) return;
    opened = what;
    if (state?.libraries.length) void tell();
  },
  /** The page was asleep, or comes back: time has passed. */
  check(): void {
    if (state?.libraries.length && !covered) void tell();
  },
  async show(password: string): Promise<void> {
    take(await api.showHidden(password));
    channel?.postMessage('shown' satisfies Message);
    if (isOpen()) void tell();
  },
  hideNow(): void {
    channel?.postMessage('hide' satisfies Message);
    void hide();
  },
  /** Hides one more. Unless the others are shown, it goes at once. */
  async add(library: string): Promise<void> {
    const next = await api.setHidden(library, true);
    if (next.libraries.includes(library)) {
      take(next);
      channel?.postMessage('shown' satisfies Message);
      void tell();
    } else {
      this.hideNow();
    }
  },
  async remove(library: string): Promise<void> {
    const next = await api.setHidden(library, false);
    // It does not go: it is one like the others now.
    state = { ...next, libraries: next.libraries };
    isHere = false;
    plan();
    void tell();
    channel?.postMessage('shown' satisfies Message);
  },
  async setMinutes(minutes: number): Promise<void> {
    const next = await api.setHiddenMinutes(minutes);
    if (state) state = { ...state, minutes: next.minutes };
  },
  /** The place in a book is saved before its library hides. */
  first<T>(work: Promise<T>): Promise<T> {
    saving.push(work);
    const end = (): unknown => (saving = saving.filter((other) => other !== work));
    work.then(end, end);
    return work;
  },
  /** For the keys of the page, and of the frames in it. */
  onKey(e: KeyboardEvent): void {
    if (e.key !== HIDE_KEY || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    if (!state?.libraries.length || covered) return;
    e.preventDefault();
    e.stopPropagation();
    this.hideNow();
  },
};
