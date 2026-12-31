import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { render, screen } from '@testing-library/svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import AuditLog from '../src/components/AuditLog.svelte';
import { api } from '../src/lib/api';
import { messages } from '../src/lib/i18n';

const SERVER = join(__dirname, '../../backend/src');
const code = readdirSync(SERVER, { recursive: true, encoding: 'utf8' })
  .filter((file) => file.endsWith('.rs'))
  .map((file) => readFileSync(join(SERVER, file), 'utf8'));

/** What the server writes in details, in quotes at the start of calls or of pairs. */
function names(call: RegExp, name: RegExp): string[] {
  const calls = code.flatMap((text) => [...text.matchAll(call)].map((found) => found[1]));
  return [...new Set(calls.flatMap((text) => [...text.matchAll(name)].map((found) => found[1])))];
}

afterEach(() => vi.restoreAllMocks());

describe('the audit log', () => {
  it('has a text for the details that the server writes', () => {
    const details = names(/audit::detail\(([^,]*),/g, /"(\w+)"/g);
    details.push(...names(/details\[("\w+")\] = /g, /"(\w+)"/g));
    expect(details).toContain('undo');
    const fields = names(/audit::fields\(&\[(.*?)\]\)/gs, /\(\s*"(\w+)"/g);
    expect(details).toContain('active');
    expect(fields).toContain('email');
    for (const texts of Object.values(messages)) {
      for (const name of details) expect(texts[`audit_detail_${name}`], name).toBeTruthy();
      for (const name of fields) expect(texts[`audit_value_${name}`], name).toBeTruthy();
    }
  });

  it('tells what someone loses', async () => {
    const entry = {
      id: 1,
      at: '2026-01-02T03:04:05Z',
      action: 'account.change',
      outcome: 'success',
      details: { active: false, global_admin: false, can_download: false, fields: ['email'] },
    };
    const answer = { entries: [entry], more: false, retention_days: 365 };
    vi.spyOn(api, 'audit').mockResolvedValue(answer as never);
    render(AuditLog);
    const line = await screen.findByText(/compte désactivé/);
    expect(line.textContent).toContain('sans être admin global');
    expect(line.textContent).toContain('adresse e-mail');
    expect(line.textContent).not.toContain('téléchargement');
  });
});
