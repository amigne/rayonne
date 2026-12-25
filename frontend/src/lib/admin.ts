/** The tabs of the administration page, by section. */
export const sections = [
  { name: 'section_users', tabs: ['accounts', 'invitations', 'registration'] },
  { name: 'section_libraries', tabs: ['access'] },
  { name: 'section_books', tabs: ['sources', 'absent', 'ai'] },
  { name: 'section_system', tabs: ['email', 'audit'] },
] as const;

export type Tab = (typeof sections)[number]['tabs'][number];

/** What those who only administer libraries can use. */
const LIBRARIES: Tab[] = ['access'];

/** The sections that have something for this person. */
export function sectionsFor(globalAdmin: boolean): { name: string; tabs: Tab[] }[] {
  return sections
    .map(({ name, tabs }) => ({
      name,
      tabs: tabs.filter((tab) => globalAdmin || LIBRARIES.includes(tab)),
    }))
    .filter(({ tabs }) => tabs.length);
}

const HASH = '#admin';

/** Whether the address is that of the administration page. */
export const isAdminAddress = (hash: string): boolean =>
  hash === HASH || hash.startsWith(`${HASH}/`);
export const addressOf = (tab: Tab): string => `${HASH}/${tab}`;

/** The tab of an address, or the first one. */
export function tabOf(hash: string, globalAdmin: boolean): Tab {
  const tabs = sectionsFor(globalAdmin).flatMap((section) => section.tabs);
  return tabs.find((tab) => hash === addressOf(tab)) ?? tabs[0];
}
