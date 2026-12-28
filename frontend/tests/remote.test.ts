import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { openPartially } from '../src/lib/remote';

const part = () =>
  new Response('abcd', { status: 206, headers: { 'Content-Range': 'bytes 0-3/10', ETag: '"e"' } });
const refused = (status: number) => new Response('', { status });

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function open(...answers: (Response | Error)[]) {
  const get = vi.fn(async () => {
    const answer = answers.shift()!;
    if (answer instanceof Error) throw answer;
    return answer;
  });
  vi.stubGlobal('fetch', get);
  const opened = openPartially('/file', new AbortController().signal).then(
    (file) => file.size,
    (e) => e.status ?? 'no answer',
  );
  await vi.runAllTimersAsync();
  return { result: await opened, asked: get.mock.calls.length };
}

it('opens a file in spite of a passing failure', async () => {
  expect(await open(new TypeError(), part())).toEqual({ result: 10, asked: 2 });
  expect(await open(refused(502), refused(502), part())).toEqual({ result: 10, asked: 3 });
});

it('gives up after some failures, and at once when it is refused', async () => {
  const lost = () => new TypeError();
  expect(await open(lost(), lost(), lost())).toEqual({ result: 'no answer', asked: 3 });
  expect(await open(refused(404))).toEqual({ result: 404, asked: 1 });
});
