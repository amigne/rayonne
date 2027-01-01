/** What a form about many books asks for. */

import type { ListChange, Together } from './api';
import type { DocumentType } from './browse.svelte';
import { roles } from './people';

/** What becomes of a property. Nothing changes unless someone chooses it. */
export type Mode = 'keep' | 'set' | 'change' | 'replace' | 'empty';

export interface Entry {
  mode: Mode;
  /** Of a property with one value. */
  value: string;
  add: string[];
  remove: string[];
  replace: string[];
}
export const entry = (): Entry => ({ mode: 'keep', value: '', add: [], remove: [], replace: [] });

/** Whether an entry says what to do, once its mode is chosen. */
export function isComplete({ mode, value, add, remove, replace }: Entry): boolean {
  if (mode === 'set') return value.trim() !== '';
  if (mode === 'change') return add.length + remove.length > 0;
  return mode !== 'replace' || replace.length > 0;
}

const listOf = ({ mode, add, remove, replace }: Entry): ListChange =>
  mode === 'replace'
    ? { replace }
    : { ...(add.length && { add }), ...(remove.length && { remove }) };

/** The request for these entries, by property: a role, or `#label` for a column. */
export function changeOf(entries: Record<string, Entry>, numberFrom: number | null): Together {
  const change: Together = {};
  const empty: string[] = [];
  for (const [name, one] of Object.entries(entries)) {
    if (one.mode === 'keep') continue;
    const role = roles.find((role) => role === name);
    if (one.mode === 'empty') empty.push(name);
    else if (name.startsWith('#')) {
      const list = one.mode === 'set' ? { replace: [one.value] } : listOf(one);
      change.custom = { ...change.custom, [name.slice(1)]: list };
    } else if (role) change.roles = { ...change.roles, [role]: listOf(one) };
    else if (name === 'type') change.type = one.value as DocumentType;
    else if (name === 'series' || name === 'publisher' || name === 'pubdate') {
      change[name] = one.value.trim();
    } else if (name === 'authors' || name === 'languages' || name === 'tags') {
      change[name] = listOf(one);
    }
  }
  if (numberFrom !== null) change.number_from = numberFrom;
  if (empty.length) change.empty = empty;
  return change;
}
