/** Giving the same values to many books, and putting the former ones back. */

import { get } from 'svelte/store';
import { api, ApiError, type ManyEdited, type Together } from './api';
import { follow } from './follow';
import { countBooks, explain, fill, t } from './i18n';
import { moves } from './moves.svelte';
import { notices } from './notices.svelte';

const told = (key: string, books: number): string =>
  get(fill)(get(t)(key), { books: get(countBooks)(books) });

/** Starts a change. The promise is for the start: a message tells the rest. */
export async function editTogether(
  library: string,
  books: string[],
  change: Together,
): Promise<void> {
  const { id, total } = await api.editTogether(library, books, change);
  void show(id, total, false);
}

async function putBack(id: string): Promise<void> {
  try {
    const { total } = await api.undoTogether(id);
    await show(id, total, true);
  } catch (e) {
    notices.add({ text: get(explain)(e), error: true });
  }
}

/** Why no book changed, with the one that prevented it. */
function failure({ error, error_book, interrupted }: ManyEdited): string {
  if (interrupted) return `${get(t)('edit_failed')} ${get(t)('move_interrupted')}`;
  if (!error) return '';
  const why = get(explain)(new ApiError(400, error.error, error.code, error.params));
  const book = error_book ? get(fill)(get(t)('edit_failed_book'), { title: error_book }) : '';
  return [get(t)('edit_failed'), book, why].filter(Boolean).join(' ');
}

async function show(id: string, all: number, isUndo: boolean): Promise<void> {
  const notice = notices.add({
    text: told(isUndo ? 'edit_undoing' : 'editing_many', all),
    error: false,
    progress: { done: 0, all },
  });
  let result: Parameters<typeof notices.add>[0];
  try {
    const state = await follow(
      () => api.edited(id),
      ({ done }) => notices.change(notice, { progress: { done, all } }),
    );
    const failed = failure(state);
    if (state.changed) moves.changed();
    result = {
      text: failed || told(isUndo ? 'edit_undone' : 'edited_many', state.changed),
      error: Boolean(failed),
      progress: undefined,
      ...(!isUndo && state.changed && { undo: () => putBack(id) }),
    };
  } catch (e) {
    result = { text: get(explain)(e), error: true, progress: undefined };
  }
  // Its progress may have been closed; the result still matters.
  if (!notices.change(notice, result) && !notices.isCleared(notice)) notices.add(result);
}
