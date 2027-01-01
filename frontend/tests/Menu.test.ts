import { render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import Menu from '../src/components/Menu.svelte';
import { html } from './text';

function setup() {
  const items = ['Import', 'Export', 'Trash'].map((label) => ({ label, run: vi.fn() }));
  render(Menu, { label: 'Manage', items, trigger: html('<span>…</span>') });
  return { items, button: screen.getByRole('button', { name: 'Manage' }), user: userEvent.setup() };
}
const focused = () => document.activeElement?.textContent;

it('opens on its first action', async () => {
  const { button, user } = setup();
  expect(button.getAttribute('aria-expanded')).toBe('false');
  await user.click(button);
  expect(button.getAttribute('aria-expanded')).toBe('true');
  expect(focused()).toBe('Import');
});

it('is used with the keyboard', async () => {
  const { button, user } = setup();
  button.focus();
  await user.keyboard('{Enter}{ArrowDown}');
  expect(focused()).toBe('Export');
  await user.keyboard('{End}{ArrowDown}');
  expect(focused()).toBe('Import');
  await user.keyboard('{ArrowUp}');
  expect(focused()).toBe('Trash');
  await user.keyboard('{Home}');
  expect(focused()).toBe('Import');
  await user.keyboard('{Escape}');
  expect(screen.queryByRole('menu')).toBeNull();
  expect(document.activeElement).toBe(button);
});

it('runs an action once closed, with the focus on the button', async () => {
  const { items, button, user } = setup();
  items[1].run.mockImplementation(() => expect(document.activeElement).toBe(button));
  await user.click(button);
  await user.click(screen.getByRole('menuitem', { name: 'Export' }));
  expect(items[1].run).toHaveBeenCalledOnce();
  expect(items[0].run).not.toHaveBeenCalled();
  expect(screen.queryByRole('menu')).toBeNull();
});

it('closes when something else is touched', async () => {
  const { button, user } = setup();
  await user.click(button);
  await user.click(document.body);
  expect(screen.queryByRole('menu')).toBeNull();
});

it('tells which item is chosen, and starts there', async () => {
  const items = ['EPUB', 'PDF'].map((label) => ({
    label,
    run: vi.fn(),
    chosen: label === 'PDF',
  }));
  render(Menu, { label: 'Format', items, trigger: html('<span>…</span>') });
  const user = userEvent.setup();
  screen.getByRole('button', { name: 'Format' }).focus();
  await user.keyboard('{Enter}');
  const chosen = screen.getByRole('menuitemradio', { name: 'PDF', checked: true });
  expect(document.activeElement).toBe(chosen);
  await user.keyboard('{ArrowUp}{Enter}');
  expect(items[0].run).toHaveBeenCalledOnce();
  expect(screen.queryByRole('menu')).toBeNull();
});

it('has two actions with the same name', async () => {
  const items = ['A shop', 'A shop'].map((label) => ({ label, href: 'https://example.org' }));
  render(Menu, { label: 'Find', items, trigger: html('<span>…</span>') });
  await userEvent.click(screen.getByRole('button', { name: 'Find' }));
  expect(screen.getAllByRole('menuitem')).toHaveLength(2);
});
