import { describe, expect, it } from 'vitest';
import { scanTexts, type Scan } from '../src/lib/scans';

const scan: Scan = {
  format: 'PDF',
  state: 'done',
  missing: null,
  pages: 10,
  read: 10,
  failed: 0,
  poor: 0,
  again: 0,
  can_again: true,
  copy: null,
  has_text: true,
  languages: ['fra'],
};

describe('what is told of scanned pages', () => {
  it('warns of mistakes once some text is there', () => {
    expect(scanTexts(scan)).toEqual(['scan_recognised']);
    expect(scanTexts({ ...scan, state: 'waiting', read: 4 })).toEqual([
      'scan_waiting',
      'scan_recognised',
    ]);
    expect(scanTexts({ ...scan, read: 9, failed: 1 })).toEqual(['scan_recognised', 'scan_failed']);
  });

  it('follows the second reading', () => {
    expect(scanTexts({ ...scan, again: 2 })).toEqual(['scan_recognised', 'scan_second_waiting']);
    expect(scanTexts({ ...scan, state: 'waiting', again: 2 })).not.toContain('scan_second_waiting');
    expect(scanTexts({ ...scan, poor: 1 })).toEqual(['scan_recognised', 'scan_poor']);
  });

  it('tells why there is none', () => {
    const none = { ...scan, read: 0, has_text: false };
    for (const state of ['left', 'language', 'unavailable', 'waiting'] as const) {
      expect(scanTexts({ ...none, state })).toEqual([`scan_${state}`]);
    }
    // Blank pages.
    expect(scanTexts(none)).toEqual([]);
  });

  it('does not complain when the rest was left', () => {
    expect(scanTexts({ ...scan, state: 'left', read: 4 })).toEqual(['scan_recognised']);
  });
});
