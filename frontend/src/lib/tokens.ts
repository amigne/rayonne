/** What an API token can do, as the server names it. */
export const RIGHTS = [
  'catalogue',
  'download',
  'read_online',
  'add',
  'edit',
  'trash',
  'delete',
  'personal',
] as const;
export type Right = (typeof RIGHTS)[number];

export interface ApiToken {
  id: string;
  name: string;
  /** The domain of an assistant that was connected by signing in. Null for a token to copy. */
  assistant: string | null;
  created_at: string;
  last_used_at: string | null;
  revoked: boolean;
  /** Null for those made when there was no choice: they have full access. */
  rights: Right[] | null;
  /** Null for all those of the owner. */
  libraries: string[] | null;
  /** Null for never. */
  expires_at: string | null;
  ended: boolean;
  ends_soon: boolean;
}

/** Ready choices. Deleting for good is in none of them. */
export const PRESETS: Record<'read' | 'reader' | 'assistant' | 'manage', readonly Right[]> = {
  read: ['catalogue'],
  reader: ['catalogue', 'download'],
  assistant: ['catalogue', 'read_online'],
  manage: ['catalogue', 'add', 'edit', 'trash'],
};
export type Preset = keyof typeof PRESETS | 'own';

/** The ready choice that has these very rights. */
export function presetOf(rights: readonly Right[]): Preset {
  const same = (preset: readonly Right[]) =>
    preset.length === rights.length && preset.every((right) => rights.includes(right));
  const found = Object.entries(PRESETS).find(([, preset]) => same(preset));
  return (found?.[0] as Preset | undefined) ?? 'own';
}

export const ENDS = ['30', '90', '365', 'date', 'never'] as const;
export type End = (typeof ENDS)[number];

/** When a token ends, in ISO 8601: after some days, or once the day chosen is over. */
export function endOf(end: End, day: string, now = new Date()): string | null {
  if (end === 'never') return null;
  if (end === 'date') {
    const [year, month, date] = day.split('-').map(Number);
    return new Date(year!, month! - 1, date! + 1).toISOString();
  }
  return new Date(now.getTime() + Number(end) * 86_400_000).toISOString();
}
