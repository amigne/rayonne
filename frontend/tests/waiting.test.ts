import { render, screen } from '@testing-library/svelte';
import { expect, it, vi } from 'vitest';
import Waiting from '../src/components/Waiting.svelte';

const shown = () => document.body.textContent!.replace(/\s+/g, ' ').trim();

it('tells the part that came, but not when it is soon there', async () => {
  vi.useFakeTimers();
  try {
    const text = 'Chargement…';
    const { rerender } = render(Waiting, { text, received: null });
    expect(shown()).toBe('');
    await vi.advanceTimersByTimeAsync(400);
    expect(shown()).toBe(text);

    const bar = () => screen.getByRole<HTMLProgressElement>('progressbar', { name: text });
    await rerender({ text, received: { bytes: 30_000_000, total: 120_000_000 } });
    expect(shown()).toMatch(/25 % · .+ sur .+/);
    expect(bar().value).toBe(25);
    await rerender({ text, received: { bytes: 90_000_000, total: 120_000_000 } });
    expect(bar().value).toBe(75);

    // A proxy can leave the size out.
    await rerender({ text, received: { bytes: 90_000_000, total: null } });
    expect(screen.queryByRole('progressbar')).toBeNull();
    expect(shown()).not.toBe(text);
  } finally {
    vi.useRealTimers();
  }
});
