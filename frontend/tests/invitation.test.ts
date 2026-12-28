import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, test, vi } from 'vitest';
import AcceptInvitation from '../src/components/AcceptInvitation.svelte';
import { api } from '../src/lib/api';

afterEach(() => void vi.restoreAllMocks());

test('an invitation is only called invalid by the server', async () => {
  const get = vi.spyOn(api, 'getInvitation').mockRejectedValueOnce(new TypeError('offline'));
  render(AcceptInvitation, { token: 'x', onDone: () => {} });
  expect((await screen.findByRole('alert')).textContent).not.toContain('invalide');
  get.mockResolvedValueOnce({ valid: true, email: 'ada@example.org' });
  await userEvent.click(screen.getByRole('button', { name: 'Réessayer' }));
  expect(await screen.findByText('ada@example.org')).toBeTruthy();
});

test('an invitation that is over is told so', async () => {
  vi.spyOn(api, 'getInvitation').mockResolvedValue({ valid: false });
  render(AcceptInvitation, { token: 'x', onDone: () => {} });
  expect((await screen.findByRole('alert')).textContent).toContain('invalide');
});
