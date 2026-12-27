import { describe, expect, it } from 'vitest';
import { askedIn, SAFE } from '../src/lib/connect';
import { PRESETS } from '../src/lib/tokens';

describe('an assistant that connects', () => {
  it('has its own page, with what it asks for in the address', () => {
    expect(askedIn({ pathname: '/', search: '?client_id=a' })).toBeNull();
    const search = '?client_id=https%3A%2F%2Fa.example%2Fc.json&state=a%26b';
    expect(askedIn({ pathname: '/oauth/authorize', search })).toEqual({
      client_id: 'https://a.example/c.json',
      state: 'a&b',
    });
    expect(askedIn({ pathname: '/oauth/authorize', search: '' })).toEqual({});
  });

  it('gets the ready choice of assistants, unless the person gives more', () => {
    expect([...SAFE].sort()).toEqual([...PRESETS.assistant].sort());
  });
});
