import { describe, expect, it } from 'vitest';
import { endOf, PRESETS, presetOf } from '../src/lib/tokens';

describe('what an API token can do', () => {
  it('never deletes for good without being asked', () => {
    for (const rights of Object.values(PRESETS)) expect(rights).not.toContain('delete');
  });

  it('knows the ready choices, whatever the order', () => {
    expect(presetOf(['download', 'catalogue'])).toBe('reader');
    expect(presetOf(['catalogue'])).toBe('read');
    expect(presetOf(['read_online', 'catalogue'])).toBe('assistant');
    expect(presetOf(['catalogue', 'personal'])).toBe('own');
    expect(presetOf([])).toBe('own');
  });

  it('ends after some days, or with the day that was chosen', () => {
    const now = new Date('2026-12-27T10:00:00Z');
    expect(endOf('30', '', now)).toBe('2027-01-26T10:00:00.000Z');
    expect(endOf('never', '')).toBeNull();
    // At the end of this day, where the person is.
    expect(endOf('date', '2026-12-31')).toBe(new Date(2027, 0, 1).toISOString());
  });
});
