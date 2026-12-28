/** What people do in a comic, in the order in which it is shown. */
export const roles = [
  'writer',
  'artist',
  'inker',
  'colorist',
  'letterer',
  'cover_artist',
  'translator',
] as const;
export type Role = (typeof roles)[number];
export type Roles = Partial<Record<Role, string[]>>;

export interface People {
  /** Those who wrote or drew it, and those whose role is not known. */
  authors: string[];
  roles: Roles;
}

const has = (roles: Roles, among: readonly Role[], name: string): boolean =>
  among.some((role) => roles[role]?.includes(name));
const isMain = (roles: Roles, name: string) => has(roles, ['writer', 'artist'], name);

/** Authors whose role is not known. */
export function withoutRole(people: People): string[] {
  return people.authors.filter((name) => !has(people.roles, roles, name));
}

/** The same people, but for those without a role. */
export function setWithoutRole(people: People, names: string[]): People {
  const others = people.authors.filter((name) => has(people.roles, roles, name));
  return { ...people, authors: [...others, ...names] };
}

/** The same people, but for those who have this role. */
export function setRole(people: People, role: Role, names: string[]): People {
  const removed = (people.roles[role] ?? []).filter((name) => !names.includes(name));
  const now = { ...people.roles, [role]: names };
  const stays = (name: string) =>
    isMain(now, name) || (!has(now, roles, name) && !removed.includes(name));
  const authors = [...people.authors.filter(stays), ...names.filter((name) => isMain(now, name))];
  return { authors: [...new Set(authors)], roles: now };
}
