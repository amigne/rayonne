import { afterEach, describe, expect, it, vi } from 'vitest';
import { reloadAt, takeReading, whyMissing } from '../src/lib/parts';

const page = (script: string) =>
  `<script type="module" src="${script}"></script><div id="app"></div>`;

function answers(answer: () => Promise<Response>): void {
  document.head.innerHTML = '<script type="module" src="/assets/index-a.js"></script>';
  vi.stubGlobal('fetch', vi.fn(answer));
}

afterEach(() => {
  vi.unstubAllGlobals();
  document.head.innerHTML = '';
});

describe('a part of the interface that does not load', () => {
  it('is gone when the server has another version', async () => {
    answers(async () => new Response(page('/assets/index-b.js')));
    expect(await whyMissing()).toBe('new_version');
  });

  it('is missing for another reason when the page is up to date', async () => {
    answers(async () => new Response(page('/assets/index-a.js')));
    expect(await whyMissing()).toBe('unknown');
  });

  it('does not take the page of a proxy for a new version', async () => {
    answers(async () => new Response('Sign in to the network'));
    expect(await whyMissing()).toBe('unknown');
    answers(async () => new Response(page('/assets/index-b.js'), { status: 503 }));
    expect(await whyMissing()).toBe('unknown');
  });

  it('is out of reach without a connection', async () => {
    answers(() => Promise.reject(new TypeError('Failed to fetch')));
    expect(await whyMissing()).toBe('no_answer');
  });
});

it('comes back once to the document that was read', () => {
  const reload = vi.fn();
  const reading = { bookId: 'b', format: 'PDF', passage: { location: { page: 3 } } };
  reloadAt(reading, reload);
  expect(reload).toHaveBeenCalledOnce();
  expect(takeReading()).toEqual(reading);
  expect(takeReading()).toBeNull();
});
