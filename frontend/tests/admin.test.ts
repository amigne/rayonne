import { describe, expect, it } from 'vitest';
import { addressOf, isAdminAddress, sectionsFor, tabOf } from '../src/lib/admin';
import { messages } from '../src/lib/i18n';

const tabs = (globalAdmin: boolean) => sectionsFor(globalAdmin).flatMap(({ tabs }) => tabs);

describe('the tabs of the administration', () => {
  it('are only those that someone can use, without an empty section', () => {
    expect(tabs(true)).toHaveLength(9);
    expect(new Set(tabs(true)).size).toBe(9);
    expect(sectionsFor(false)).toEqual([{ name: 'section_libraries', tabs: ['access'] }]);
  });

  it('have a name in each language', () => {
    for (const texts of Object.values(messages)) {
      for (const { name, tabs } of sectionsFor(true)) {
        for (const key of [name, ...tabs.map((tab) => `tab_${tab}`)]) {
          expect(texts[key], key).toBeTruthy();
        }
      }
    }
  });

  it('are found again from the address', () => {
    for (const tab of tabs(true)) {
      expect(isAdminAddress(addressOf(tab))).toBe(true);
      expect(tabOf(addressOf(tab), true)).toBe(tab);
    }
    expect(tabOf('', true)).toBe('accounts');
    expect(tabOf('#admin/nothing', true)).toBe('accounts');
    // Not one that this person may see.
    expect(tabOf(addressOf('email'), false)).toBe('access');
    expect(isAdminAddress('')).toBe(false);
    expect(isAdminAddress('#administrator')).toBe(false);
  });
});
