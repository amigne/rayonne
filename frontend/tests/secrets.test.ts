import { cleanup, render, screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { flushSync, type Component } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import AiSettings from '../src/components/AiSettings.svelte';
import MailSettings from '../src/components/MailSettings.svelte';
import RegistrationSettings from '../src/components/RegistrationSettings.svelte';
import SourceSettings from '../src/components/SourceSettings.svelte';
import VoyageSettings from '../src/components/VoyageSettings.svelte';
import { api } from '../src/lib/api';
import { messages } from '../src/lib/i18n';
import { unsaved } from '../src/lib/unsaved.svelte';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const ai = (saved: boolean) => ({
  provider: 'anthropic',
  anthropic_key_set: saved,
  openai_key_set: false,
  voyage_key_set: saved,
});

/** Each form: its field, what the server says about it, and what it calls. */
const forms: [string, Component, string, string, (saved: boolean) => object, string, string][] = [
  ['AI', AiSettings, 'ai_key', 'adminGetAi', ai, 'adminSetAi', 'anthropic_api_key'],
  ['Voyage', VoyageSettings, 'voyage_key', 'adminGetAi', ai, 'adminSetAi', 'voyage_api_key'],
  [
    'email',
    MailSettings,
    'smtp_password',
    'adminGetSmtp',
    (saved) => ({ smtp_password_set: saved }),
    'adminSetSmtp',
    'smtp_password',
  ],
  [
    'captcha',
    RegistrationSettings,
    'captcha_secret',
    'adminGetRegistration',
    (saved) => ({
      registration_mode: 'open',
      captcha_enabled: true,
      captcha_site_key: 'site',
      captcha_secret_set: saved,
    }),
    'adminSetRegistration',
    'captcha_secret',
  ],
  [
    'Google Books',
    SourceSettings,
    'src_google_key',
    'adminGetSources',
    (saved) => ({
      open_library: true,
      bnf: true,
      dnb: true,
      bne: true,
      google_books: true,
      google_books_key_set: saved,
    }),
    'adminSetSources',
    'google_books_key',
  ],
];

describe.each(forms)('the secret of the form %s', (_, form, label, get, settings, set, name) => {
  const field = () =>
    screen.findByLabelText<HTMLInputElement>(new RegExp(`^${messages.fr[label]}`));
  function open(saved: boolean) {
    const methods = api as unknown as Record<string, () => Promise<object>>;
    vi.spyOn(methods, get).mockResolvedValue(settings(saved));
    const sent = vi.spyOn(methods, set).mockResolvedValue(settings(saved));
    render(form);
    return { sent, user: userEvent.setup() };
  }
  const save = () => screen.getByRole('button', { name: messages.fr.save });

  it('shows asterisks when there is one, and sends nothing until something is typed', async () => {
    const { sent, user } = open(true);
    const input = await field();
    expect(input.placeholder).toBe('********');
    expect(input.value).toBe('');
    const description = document.getElementById(input.getAttribute('aria-describedby')!);
    expect(description?.textContent).toBe(messages.fr.secret_saved);
    await user.click(input);
    await user.tab();
    flushSync();
    expect(unsaved.any).toBe(false);
    await user.click(save());
    expect(sent).toHaveBeenCalledOnce();
    expect(sent.mock.calls[0]).toEqual([
      expect.not.objectContaining({ [name]: expect.anything() }),
    ]);
    expect(JSON.stringify(sent.mock.calls)).not.toContain('*');
  });

  it('is replaced by what is typed', async () => {
    const { sent, user } = open(true);
    const input = await field();
    await user.type(input, 'new');
    await user.clear(input);
    expect(input.value).toBe('');
    expect(input.placeholder).toBe('********');
    await user.type(input, 'other');
    await user.click(save());
    expect(sent.mock.calls[0]).toEqual([expect.objectContaining({ [name]: 'other' })]);
  });

  it('shows nothing when there is none', async () => {
    open(false);
    const input = await field();
    expect(input.placeholder).toBe('');
    expect(input.hasAttribute('aria-describedby')).toBe(false);
  });
});

it('follows the provider of the AI, and goes away with the key', async () => {
  vi.spyOn(api, 'adminGetAi').mockResolvedValue(ai(true) as never);
  vi.spyOn(api, 'adminSetAi').mockResolvedValue(ai(false) as never);
  render(AiSettings);
  const user = userEvent.setup();
  const placeholder = async () =>
    (await screen.findByLabelText<HTMLInputElement>(new RegExp(`^${messages.fr.ai_key}`)))
      .placeholder;
  expect(await placeholder()).toBe('********');
  const provider = screen.getByRole('combobox');
  await user.selectOptions(provider, 'openai');
  expect(await placeholder()).toBe('');
  await user.selectOptions(provider, 'anthropic');
  expect(await placeholder()).toBe('********');
  await user.click(screen.getByRole('button', { name: messages.fr.ai_remove_key }));
  expect(await placeholder()).toBe('');
});
