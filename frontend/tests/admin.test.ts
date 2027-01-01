import { describe, expect, it } from 'vitest';
import { addressOf, isAdminAddress, sections, tabOf, type Tab } from '../src/lib/admin';
import { messages } from '../src/lib/i18n';

const tabs = sections.flatMap(({ tabs }): readonly string[] => tabs) as Tab[];

describe('the tabs of the administration', () => {
  it('are each there once, and none is about access to libraries', () => {
    expect(tabs).toHaveLength(10);
    expect(new Set(tabs).size).toBe(10);
    expect(tabs).not.toContain('access');
  });

  it('have a name in each language', () => {
    for (const texts of Object.values(messages)) {
      for (const { name, tabs } of sections) {
        for (const key of [name, ...tabs.map((tab) => `tab_${tab}`)]) {
          expect(texts[key], key).toBeTruthy();
        }
      }
    }
  });

  it('are found again from the address', () => {
    for (const tab of tabs) {
      expect(isAdminAddress(addressOf(tab))).toBe(true);
      expect(tabOf(addressOf(tab))).toBe(tab);
    }
    expect(tabOf('')).toBe('accounts');
    expect(tabOf('#admin/nothing')).toBe('accounts');
    // The address of a former tab.
    expect(tabOf('#admin/access')).toBe('accounts');
    expect(isAdminAddress('')).toBe(false);
    expect(isAdminAddress('#administrator')).toBe(false);
  });
});
