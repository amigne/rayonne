import { fireEvent, render, screen } from '@testing-library/svelte';
import { expect, test } from 'vitest';
import ListInput from '../src/components/ListInput.svelte';

test('a typed name is only added after the click that leaves the field', async () => {
  render(ListInput, { label: 'Tags', values: [] });
  const field = screen.getByLabelText<HTMLInputElement>('Tags');
  await fireEvent.input(field, { target: { value: 'Classic' } });
  await fireEvent.pointerDown(document.body);
  await fireEvent.blur(field);
  // What is below has not moved.
  expect(screen.queryByRole('listitem')).toBeNull();
  await fireEvent.pointerUp(document.body);
  expect((await screen.findByRole('listitem')).textContent).toContain('Classic');
  expect(field.value).toBe('');

  await fireEvent.input(field, { target: { value: 'Novel' } });
  await fireEvent.blur(field);
  expect(screen.getAllByRole('listitem')).toHaveLength(2);
});
