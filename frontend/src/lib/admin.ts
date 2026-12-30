/** The tabs of the administration page, by section. Only global administrators see it. */
export const sections = [
  { name: 'section_users', tabs: ['accounts', 'invitations', 'registration'] },
  { name: 'section_books', tabs: ['sources', 'shops', 'absent', 'ai', 'assistants'] },
  { name: 'section_system', tabs: ['email', 'audit'] },
] as const;

export type Tab = (typeof sections)[number]['tabs'][number];

const HASH = '#admin';

/** Whether the address is that of the administration page. */
export const isAdminAddress = (hash: string): boolean =>
  hash === HASH || hash.startsWith(`${HASH}/`);
export const addressOf = (tab: Tab): string => `${HASH}/${tab}`;

/** The tab of an address, or the first one. */
export function tabOf(hash: string): Tab {
  const tabs = sections.flatMap((section): readonly Tab[] => section.tabs);
  return tabs.find((tab) => hash === addressOf(tab)) ?? tabs[0];
}
