import { defineConfig, devices } from '@playwright/test';
import type { Options } from './e2e/fixtures';

// Makes the illustrations of docs/users again: `pnpm run docs:images`. It runs once for
// each language, because each needs a server with nothing in it.
const screen = { ...devices['Desktop Chrome'], viewport: { width: 1100, height: 720 } };

export default defineConfig<Options>({
  testDir: 'e2e/guide',
  testMatch: 'illustrations.ts',
  globalSetup: './e2e/server.ts',
  workers: 1,
  timeout: 240_000,
  expect: { timeout: 30_000 },
  reporter: 'list',
  use: { actionTimeout: 15_000, colorScheme: 'light' },
  projects: [
    { name: 'fr', use: { ...screen, language: 'fr', locale: 'fr' } },
    { name: 'en', use: { ...screen, language: 'en', locale: 'en' } },
  ],
});
