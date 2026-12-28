import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, it, vi } from 'vitest';
import Modal from '../src/components/Modal.svelte';
import { html } from './text';

let opener: HTMLButtonElement;
beforeEach(() => {
  opener = document.body.appendChild(document.createElement('button'));
  opener.focus();
});

function open(body = '<p><input aria-label="Name" /><button>Save</button></p>') {
  const onClose = vi.fn();
  const { unmount } = render(Modal, { title: 'New library', onClose, children: html(body) });
  return { onClose, unmount, user: userEvent.setup() };
}

it('is announced, and starts in its content', () => {
  open();
  const dialog = screen.getByRole('dialog', { name: 'New library' });
  expect(dialog.getAttribute('aria-modal')).toBe('true');
  expect(document.activeElement).toBe(screen.getByLabelText('Name'));
});

it('starts on the close button when there is nothing to fill in', () => {
  open('<p>Done</p>');
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Fermer' }));
});

it('keeps the focus, then gives it back', async () => {
  const { user, unmount } = open();
  await user.tab();
  expect(document.activeElement?.textContent).toBe('Save');
  await user.tab();
  expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Fermer' }));
  await user.tab({ shift: true });
  expect(document.activeElement?.textContent).toBe('Save');
  unmount();
  expect(document.activeElement).toBe(opener);
});

it('closes with Escape, its button or a click beside it, but not inside', async () => {
  const { user, onClose } = open();
  await user.click(screen.getByLabelText('Name'));
  expect(onClose).not.toHaveBeenCalled();
  await user.keyboard('{Escape}');
  await user.click(screen.getByRole('button', { name: 'Fermer' }));
  await user.click(document.querySelector('.backdrop')!);
  expect(onClose).toHaveBeenCalledTimes(3);
});
