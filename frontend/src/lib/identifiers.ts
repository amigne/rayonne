import { api, type BookRecord } from './api';

type Identifier = BookRecord['identifiers'][number];

/** The identifiers that a book has `now`, with only what a person changed among those `shown`. */
export function onlyChanges(
  shown: Identifier[],
  edited: Identifier[],
  now: Identifier[],
): Identifier[] {
  const value = (list: Identifier[], type: string): string | undefined =>
    list.find((i) => i.type === type)?.val;
  const isSame = ({ type }: Identifier): boolean => value(shown, type) === value(edited, type);
  return [...now.filter(isSame), ...edited.filter((i) => !isSame(i))];
}

/** The server takes identifiers as a whole list: those that came since the record was read
 * must not be lost. */
export async function keepNewIdentifiers(
  book: BookRecord,
  edit: Record<string, unknown>,
): Promise<void> {
  if (!edit.identifiers) return;
  const { identifiers } = await api.book(book.id);
  edit.identifiers = onlyChanges(book.identifiers, edit.identifiers as Identifier[], identifiers);
}
